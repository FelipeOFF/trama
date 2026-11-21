//! O contrato de saída dos hooks (I17, I18 do grill do M4b).
//!
//! O que cada hook respondeu e o que as respostas de todos os hooks de um disparo decidem juntas.
//!
//! Exit 0 aplica o JSON do stdout, quando ele é um objeto só; exit 2 bloqueia nos eventos que
//! bloqueiam, com o stderr como motivo; outro código, uma falha ao começar, o fim do prazo e um
//! JSON inválido são falhas que deixam a ação seguir. Entre vários hooks, vence a recusa mais forte
//! (`deny` > `defer` > `ask`) e todos os contextos chegam.

use serde_json::{Map, Value};
use trama_core::{HookEvent, HookNotice, HookNoticeKind};

use crate::engine::Firing;
use crate::process::Ended;

/// Como um hook recusou a ação, da mais fraca para a mais forte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Decision {
    /// Pediu confirmação (`ask`).
    Ask,
    /// Adiou a decisão (`defer`).
    Defer,
    /// Negou (`deny`, `decision: "block"` ou exit 2).
    Deny,
}

/// A recusa mais forte de um disparo, com os motivos dos hooks que recusaram assim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub decision: Decision,
    /// Os motivos, um por linha; vazio quando nenhum hook disse por quê.
    pub reason: String,
}

/// O que os hooks de um disparo decidiram juntos.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outcome {
    /// A recusa mais forte, se algum hook recusou.
    pub refusal: Option<Refusal>,
    /// Os textos que o modelo lê junto do que o evento produziu: cada `additionalContext` e, nos
    /// eventos de tool depois dela, o motivo de um exit 2 ou de um `decision: "block"`.
    pub context: Vec<String>,
    /// O input novo da tool (`updatedInput`): o do primeiro hook, na ordem da declaração, que
    /// mandou um.
    pub updated_input: Option<Map<String, Value>>,
    /// O resultado novo da tool (`updatedToolOutput`), em texto, do primeiro hook que mandou um.
    pub updated_output: Option<String>,
    /// Um aviso por coisa que um hook mudou no turno, na ordem da declaração dos hooks.
    pub notices: Vec<HookNotice>,
    /// Se o cancelamento matou algum hook antes do fim.
    pub interrupted: bool,
}

/// O que um hook respondeu.
#[derive(Debug)]
pub enum Reply {
    /// Saiu com 0: o objeto JSON do stdout, se ele era um, ou nada.
    Spoke(Option<Map<String, Value>>),
    /// Saiu com 0 com texto puro no stdout.
    Said(String),
    /// Saiu com 2, com o stderr.
    Blocked(String),
    /// Falhou: o motivo, para a pessoa.
    Failed(String),
    /// O cancelamento o matou.
    Interrupted,
    /// Não rodou, por ser de um tipo que o motor não roda.
    Silent,
}

impl Reply {
    /// A resposta de um processo que terminou assim.
    pub fn of(ended: Ended) -> Self {
        match ended {
            Ended::Exited {
                status,
                stdout,
                stderr,
            } => match status.code() {
                Some(0) => spoke(&stdout),
                Some(2) => Self::Blocked(stderr.trim().to_owned()),
                Some(code) => {
                    Self::Failed(with_stderr(format!("saiu com o código {code}"), &stderr))
                }
                None => Self::Failed(with_stderr("foi morto por um sinal".to_owned(), &stderr)),
            },
            Ended::NotStarted(error) => Self::Failed(format!("não começou: {error}")),
            Ended::TimedOut(limit) => {
                Self::Failed(format!("passou de {} s e foi morto", limit.as_secs_f64()))
            }
            Ended::Interrupted => Self::Interrupted,
        }
    }
}

/// A resposta de um hook que saiu com 0: o JSON, quando o stdout é um objeto só com espaço em
/// volta; texto puro, que só alguns eventos leem, no resto.
fn spoke(stdout: &str) -> Reply {
    let trimmed = stdout.trim();
    if trimmed.is_empty() {
        return Reply::Spoke(None);
    }
    if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
        return Reply::Said(trimmed.to_owned());
    }
    match serde_json::from_str::<Map<String, Value>>(trimmed) {
        Ok(json) => Reply::Spoke(Some(json)),
        Err(error) => Reply::Failed(format!("a saída não é um JSON válido: {error}")),
    }
}

fn with_stderr(reason: String, stderr: &str) -> String {
    match stderr.trim() {
        "" => reason,
        stderr => format!("{reason}: {stderr}"),
    }
}

/// O que o exit 2 faz no evento.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExitTwo {
    /// Bloqueia a ação, com o stderr como motivo.
    Blocks,
    /// Mostra o stderr ao modelo, sem bloquear.
    Feedback,
    /// Não muda nada.
    Ignored,
}

const fn exit_two(event: HookEvent) -> ExitTwo {
    match event {
        HookEvent::PreToolUse | HookEvent::UserPromptExpansion => ExitTwo::Blocks,
        HookEvent::PostToolUse | HookEvent::PostToolUseFailure => ExitTwo::Feedback,
        _ => ExitTwo::Ignored,
    }
}

/// Se o texto puro do stdout de um hook que saiu com 0 vai ao modelo como contexto no evento.
const fn plain_text_is_context(event: HookEvent) -> bool {
    matches!(event, HookEvent::UserPromptExpansion)
}

/// Como um texto do hook fica antes de ir à pessoa ou ao modelo: sem os segredos.
pub type Redact<'a> = &'a dyn Fn(&str) -> String;

impl Outcome {
    /// Junta a resposta do hook `label` ao que os hooks anteriores do disparo decidiram.
    pub fn absorb(&mut self, firing: &Firing, label: &str, reply: Reply, redact: Redact<'_>) {
        let mut hook = Answering {
            outcome: self,
            firing,
            label,
            redact,
        };
        match reply {
            Reply::Spoke(Some(json)) => hook.json(&json),
            Reply::Said(text) if plain_text_is_context(firing.event) => hook.context(&text),
            Reply::Spoke(None) | Reply::Said(_) | Reply::Silent => {}
            Reply::Blocked(stderr) => match exit_two(firing.event) {
                ExitTwo::Blocks => hook.refuse(Decision::Deny, &stderr),
                ExitTwo::Feedback => hook.context(&stderr),
                ExitTwo::Ignored => {}
            },
            Reply::Failed(reason) => hook.notice(HookNoticeKind::Failed, &reason),
            Reply::Interrupted => hook.outcome.interrupted = true,
        }
    }
}

/// A resposta de um hook sendo juntada ao resultado do disparo.
struct Answering<'a, 'b> {
    outcome: &'a mut Outcome,
    firing: &'a Firing,
    label: &'a str,
    redact: Redact<'b>,
}

impl Answering<'_, '_> {
    /// O que o JSON de um hook que saiu com 0 decide.
    fn json(&mut self, json: &Map<String, Value>) {
        let event = self.firing.event;
        let specific = json
            .get("hookSpecificOutput")
            .and_then(Value::as_object)
            .filter(|specific| {
                specific
                    .get("hookEventName")
                    .and_then(Value::as_str)
                    .is_none_or(|name| name == event.as_str())
            });
        if let Some(message) = text(Some(json), "systemMessage") {
            self.notice(HookNoticeKind::Message, message);
        }
        match event {
            HookEvent::PreToolUse => self.permission(json, specific),
            HookEvent::PostToolUse | HookEvent::PostToolUseFailure => self.result(json, specific),
            HookEvent::UserPromptExpansion => self.blocked(json),
            _ => {}
        }
        if let Some(context) = text(specific, "additionalContext") {
            self.context(context);
        }
    }

    /// O que um hook depois da tool muda no resultado: o `decision: "block"` acrescenta o motivo
    /// ao lado do resultado, e o `updatedToolOutput` do `PostToolUse` o troca.
    fn result(&mut self, json: &Map<String, Value>, specific: Option<&Map<String, Value>>) {
        if text(Some(json), "decision") == Some("block") {
            self.context(text(Some(json), "reason").unwrap_or_default());
        }
        let output = text(specific, "updatedToolOutput");
        if self.firing.event == HookEvent::PostToolUse
            && let Some(output) = output
            && self.outcome.updated_output.is_none()
        {
            self.notice(HookNoticeKind::Rewrote, output);
            self.outcome.updated_output = Some(output.to_owned());
        }
    }

    /// O `decision: "block"` de um evento que recusa pelo topo do JSON, com o `reason`.
    fn blocked(&mut self, json: &Map<String, Value>) {
        if text(Some(json), "decision") == Some("block") {
            self.refuse(
                Decision::Deny,
                text(Some(json), "reason").unwrap_or_default(),
            );
        }
    }

    /// A decisão e o input novo de um `PreToolUse`. O `decision` e o `reason` do topo são a forma
    /// antiga do Claude Code (`block` nega, `approve` deixa).
    fn permission(&mut self, json: &Map<String, Value>, specific: Option<&Map<String, Value>>) {
        let decision = text(specific, "permissionDecision")
            .or_else(|| text(Some(json), "decision"))
            .and_then(refusal);
        if let Some(decision) = decision {
            let reason = text(specific, "permissionDecisionReason")
                .or_else(|| text(Some(json), "reason"))
                .unwrap_or_default();
            self.refuse(decision, reason);
        }
        let input = specific
            .and_then(|specific| specific.get("updatedInput"))
            .and_then(Value::as_object);
        if let Some(input) = input
            && self.outcome.updated_input.is_none()
        {
            self.notice(
                HookNoticeKind::Rewrote,
                &Value::Object(input.clone()).to_string(),
            );
            self.outcome.updated_input = Some(input.clone());
        }
    }

    fn refuse(&mut self, decision: Decision, reason: &str) {
        self.notice(HookNoticeKind::Blocked, reason);
        let reason = (self.redact)(reason);
        let refusal = &mut self.outcome.refusal;
        match refusal {
            Some(stronger) if stronger.decision > decision => {}
            Some(same) if same.decision == decision => {
                if !reason.is_empty() {
                    if !same.reason.is_empty() {
                        same.reason.push('\n');
                    }
                    same.reason.push_str(&reason);
                }
            }
            weaker => *weaker = Some(Refusal { decision, reason }),
        }
    }

    fn context(&mut self, context: &str) {
        self.notice(HookNoticeKind::Context, context);
        let context = (self.redact)(context);
        self.outcome.context.push(context);
    }

    fn notice(&mut self, kind: HookNoticeKind, text: &str) {
        self.outcome.notices.push(HookNotice {
            event: self.firing.event,
            subject: self.firing.subject.clone(),
            hook: (self.redact)(self.label),
            kind,
            text: (self.redact)(text),
        });
    }
}

/// O texto da chave do objeto, se ela é um texto.
fn text<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    object?.get(key)?.as_str()
}

/// A recusa que uma decisão do `PreToolUse` pede: `allow` e `approve` não recusam.
fn refusal(decision: &str) -> Option<Decision> {
    match decision {
        "deny" | "block" => Some(Decision::Deny),
        "defer" => Some(Decision::Defer),
        "ask" => Some(Decision::Ask),
        _ => None,
    }
}
