//! O contrato de saída dos hooks (I17, I18 do grill do M4b), com a tabela do Claude Code
//! (`docs/research/m4b-claude-code-hooks.md` §4).
//!
//! O que cada hook respondeu e o que as respostas de todos os hooks de um disparo decidem juntas.
//!
//! - **Exit 0** aplica o JSON do stdout, quando ele é um objeto só com espaço em volta; outro
//!   texto é texto puro, que só alguns eventos leem, e um JSON que não parseia ou não segue o
//!   schema é uma falha.
//! - **Exit 2** faz o que o evento faz com ele: bloqueia, com o stderr como motivo (ou o `reason`
//!   de um JSON que também bloqueia), mostra o stderr ao modelo, mostra o stderr à pessoa ou não
//!   muda nada. Um JSON junto é lido, mas não desfaz o bloqueio.
//! - **Outro código** com um JSON válido deixa o JSON decidir; sem JSON, é uma falha.
//! - **Uma falha** (não começar, outro código, um sinal, o fim do prazo, uma saída inválida) deixa
//!   a ação seguir, salvo com `onFailure: "block"`, em que ela vale como o exit 2.
//!
//! Entre vários hooks, vence a recusa mais forte (`deny` > `defer` > `ask` > `allow`), todos os
//! contextos chegam, e o `continue: false` de um para o agente.

use std::path::Path;

use serde_json::{Map, Value};
use trama_core::{HookEvent, HookNotice, HookNoticeKind};

use crate::contract::{self, ExitTwo, Plain};
use crate::engine::Firing;
use crate::hook::{Hook, OnFailure};
use crate::limit;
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
    /// A recusa mais forte, se algum hook recusou, nos eventos que bloqueiam.
    pub refusal: Option<Refusal>,
    /// Os textos que o modelo lê junto do que o evento produziu: cada `additionalContext`, o texto
    /// puro dos eventos que o leem e, nos eventos de tool depois dela, o motivo de um exit 2 ou de
    /// um `decision: "block"`. Cada um tem até [`limit::TEXT_LIMIT`] caracteres.
    pub context: Vec<String>,
    /// O input novo da tool (`updatedInput`): o do primeiro hook, na ordem da declaração, que
    /// mandou um.
    pub updated_input: Option<Map<String, Value>>,
    /// O resultado novo da tool (`updatedToolOutput`), em texto, do primeiro hook que mandou um.
    pub updated_output: Option<String>,
    /// O pedido para o agente parar (`continue: false`), com os `stopReason`, um por linha; vazio
    /// quando nenhum hook disse por quê. Num `Stop`, ele vence o bloqueio de outro hook.
    pub halt: Option<String>,
    /// O texto puro do `PreCompact`, que vira instrução para o resumo, cortado no limite.
    pub compact_instructions: Vec<String>,
    /// O `hookSpecificOutput` de cada hook que respondeu com um, na ordem da declaração, para os
    /// campos próprios do evento.
    pub specific: Vec<Map<String, Value>>,
    /// Um aviso por coisa que um hook mudou no turno, na ordem da declaração dos hooks.
    pub notices: Vec<HookNotice>,
    /// Se o cancelamento matou algum hook antes do fim.
    pub interrupted: bool,
}

/// O que um hook respondeu.
#[derive(Debug)]
pub(crate) enum Reply {
    /// Saiu com um código, com o que escreveu.
    Exited {
        code: i32,
        stdout: String,
        stderr: String,
    },
    /// Falhou antes de responder: o motivo, para a pessoa.
    Failed(String),
    /// Passou do prazo e foi morto.
    TimedOut(String),
    /// O cancelamento o matou.
    Interrupted,
    /// Não rodou, por ser de um tipo que o motor não roda.
    Skipped,
}

impl Reply {
    /// A resposta de um processo que terminou assim.
    pub(crate) fn of(ended: Ended) -> Self {
        match ended {
            Ended::Exited {
                status,
                stdout,
                stderr,
            } => match status.code() {
                Some(code) => Self::Exited {
                    code,
                    stdout,
                    stderr: stderr.trim().to_owned(),
                },
                None => Self::Failed(with_stderr("foi morto por um sinal".to_owned(), &stderr)),
            },
            Ended::NotStarted(error) => Self::Failed(format!("não começou: {error}")),
            Ended::TimedOut(limit) => {
                Self::TimedOut(format!("passou de {} s e foi morto", limit.as_secs_f64()))
            }
            Ended::Interrupted => Self::Interrupted,
        }
    }
}

/// O stdout de um hook, como o Claude Code o lê.
#[derive(Debug)]
pub(crate) enum Stdout<'a> {
    /// Um objeto JSON só, com espaço em volta.
    Json(Map<String, Value>),
    /// Começa com `{` e termina com `}`, mas não é um objeto JSON.
    Invalid(String),
    /// Qualquer outro texto: um array e um texto JSON também contam como texto.
    Plain(&'a str),
}

impl<'a> Stdout<'a> {
    pub(crate) fn read(stdout: &'a str) -> Self {
        let trimmed = stdout.trim();
        if !(trimmed.starts_with('{') && trimmed.ends_with('}')) {
            return Self::Plain(trimmed);
        }
        match serde_json::from_str::<Map<String, Value>>(trimmed) {
            Ok(json) => Self::Json(json),
            Err(error) => Self::Invalid(error.to_string()),
        }
    }
}

fn with_stderr(reason: String, stderr: &str) -> String {
    match stderr.trim() {
        "" => reason,
        stderr => format!("{reason}: {stderr}"),
    }
}

/// Como um texto do hook fica antes de ir à pessoa ou ao modelo: sem os segredos.
pub(crate) type Redact<'a> = &'a dyn Fn(&str) -> String;

/// Quem respondeu e onde: o disparo, o hook, a redação e a pasta dos textos grandes demais.
#[derive(Clone, Copy)]
pub(crate) struct Heard<'a> {
    pub(crate) firing: &'a Firing,
    pub(crate) hook: &'a Hook,
    pub(crate) redact: Redact<'a>,
    pub(crate) outputs: Option<&'a Path>,
}

impl Outcome {
    /// Junta a resposta de um hook ao que os hooks anteriores do disparo decidiram e devolve se
    /// ele rodou bem: saiu com um código que não é o 2, sem falha.
    pub(crate) fn absorb(&mut self, reply: Reply, heard: Heard<'_>) -> bool {
        let exited = matches!(reply, Reply::Exited { code, .. } if code != 2);
        let mut hook = Answering {
            outcome: self,
            heard,
            event: heard.firing.event,
            failed: false,
        };
        match reply {
            Reply::Exited {
                code: 0, stdout, ..
            } => hook.success(&stdout),
            Reply::Exited {
                code: 2,
                stdout,
                stderr,
            } => hook.exit_two(&stdout, &stderr),
            Reply::Exited {
                code,
                stdout,
                stderr,
            } => hook.other_code(code, &stdout, &stderr),
            Reply::TimedOut(reason) if hook.event == HookEvent::PreModelSwitch => {
                hook.notice(HookNoticeKind::Failed, &reason);
                hook.refuse(Decision::Deny, &reason);
            }
            Reply::Failed(reason) | Reply::TimedOut(reason) => hook.failure(&reason),
            Reply::Interrupted => hook.outcome.interrupted = true,
            Reply::Skipped => hook.notice(
                HookNoticeKind::Skipped,
                &format!(
                    "o Trama aceita hooks do tipo `{}` e ainda não os roda",
                    heard.hook.handler.kind()
                ),
            ),
        }
        exited && !hook.failed
    }

    /// Fecha o disparo: nos eventos em que o `continue: false` vence o bloqueio de outro hook, a
    /// recusa some.
    pub(crate) fn settle(&mut self, event: HookEvent) {
        if contract::halt_wins(event) && self.halt.is_some() {
            self.refusal = None;
        }
    }
}

/// A resposta de um hook sendo juntada ao resultado do disparo.
struct Answering<'a, 'b> {
    outcome: &'a mut Outcome,
    heard: Heard<'b>,
    event: HookEvent,
    /// Se a resposta contou como falha do hook.
    failed: bool,
}

impl Answering<'_, '_> {
    fn success(&mut self, stdout: &str) {
        match Stdout::read(stdout) {
            Stdout::Json(json) => {
                self.json(&json, true);
            }
            Stdout::Plain(text) => self.plain(text),
            Stdout::Invalid(error) => {
                self.failure(&format!("a saída não é um JSON válido: {error}"));
            }
        }
    }

    fn exit_two(&mut self, stdout: &str, stderr: &str) {
        let refused = match Stdout::read(stdout) {
            Stdout::Json(json) => self.json(&json, false),
            Stdout::Invalid(_) | Stdout::Plain(_) => false,
        };
        if !refused {
            self.exit_two_effect(stderr);
        }
    }

    /// Outro código: com um JSON válido, o código é ignorado e o JSON decide, salvo quando a
    /// falha bloqueia; sem JSON, é uma falha.
    fn other_code(&mut self, code: i32, stdout: &str, stderr: &str) {
        let failure_blocks = self.failure_blocks();
        match Stdout::read(stdout) {
            Stdout::Json(json) if !failure_blocks => {
                self.json(&json, true);
            }
            _ => self.failure(&with_stderr(format!("saiu com o código {code}"), stderr)),
        }
    }

    /// Se uma falha deste hook vale como o exit 2 do evento.
    fn failure_blocks(&self) -> bool {
        (self.heard.hook.on_failure == OnFailure::Block && contract::on_failure_applies(self.event))
            || contract::any_failure_blocks(self.event)
    }

    fn failure(&mut self, reason: &str) {
        self.failed = true;
        self.notice(HookNoticeKind::Failed, reason);
        if self.failure_blocks() {
            self.exit_two_effect(reason);
        }
    }

    fn exit_two_effect(&mut self, stderr: &str) {
        match contract::exit_two(self.event) {
            ExitTwo::Blocks => self.refuse(Decision::Deny, stderr),
            ExitTwo::Feedback if !stderr.is_empty() => self.context(stderr),
            ExitTwo::Warns if !stderr.is_empty() => self.notice(HookNoticeKind::Message, stderr),
            ExitTwo::Feedback | ExitTwo::Warns | ExitTwo::Ignored => {}
        }
    }

    /// O texto puro de um hook que saiu com 0.
    fn plain(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        match contract::plain(self.event) {
            Plain::Context => self.context(text),
            Plain::Instructions => {
                let text = limit::truncated(&(self.heard.redact)(text));
                self.outcome.compact_instructions.push(text);
            }
            Plain::Ignored => {}
        }
    }

    /// O que o JSON de um hook decide; devolve se ele recusou a ação. Com `success`, um JSON fora
    /// do schema é uma falha; com exit 2, ele só é ignorado.
    fn json(&mut self, json: &Map<String, Value>, success: bool) -> bool {
        if !contract::reads_json(self.event) {
            return false;
        }
        if let Err(problem) = schema(json) {
            if success {
                self.failure(&format!(
                    "a saída não segue o schema do Claude Code: {problem}"
                ));
            }
            return false;
        }
        self.universal(json);
        let event = self.event;
        let specific = json
            .get("hookSpecificOutput")
            .and_then(Value::as_object)
            .filter(|specific| {
                text(Some(specific), "hookEventName").is_none_or(|name| name == event.as_str())
            });
        if let Some(specific) = specific
            && (success || !contract::specific_only_on_success(event))
        {
            self.outcome.specific.push(specific.clone());
        }
        let refused = self.decide(json, specific);
        if contract::takes_context(event)
            && let Some(context) = text(specific, "additionalContext")
        {
            self.context(context);
        }
        refused
    }

    /// O `systemMessage` e o `continue: false`, nos eventos que os leem.
    fn universal(&mut self, json: &Map<String, Value>) {
        if contract::shows_message(self.event)
            && let Some(message) = text(Some(json), "systemMessage")
        {
            let message = self.limited(message);
            self.notice(HookNoticeKind::Message, &message);
        }
        if contract::halts(self.event) && json.get("continue") == Some(&Value::Bool(false)) {
            self.halt(text(Some(json), "stopReason").unwrap_or_default());
        }
    }

    /// A decisão do JSON no evento; devolve se ele recusou a ação.
    fn decide(&mut self, json: &Map<String, Value>, specific: Option<&Map<String, Value>>) -> bool {
        match self.event {
            HookEvent::PreToolUse => self.tool_permission(json, specific),
            HookEvent::PreModelSwitch => self.model_permission(json, specific),
            HookEvent::PostToolUse | HookEvent::PostToolUseFailure => {
                self.result(json, specific);
                false
            }
            event if contract::top_decision_blocks(event) => self.top_decision(json),
            _ => false,
        }
    }

    /// O que um hook depois da tool muda no resultado: o `decision: "block"` acrescenta o motivo
    /// ao lado do resultado, e o `updatedToolOutput` do `PostToolUse` o troca.
    fn result(&mut self, json: &Map<String, Value>, specific: Option<&Map<String, Value>>) {
        if text(Some(json), "decision") == Some("block") {
            let reason = text(Some(json), "reason").unwrap_or_default();
            if !reason.is_empty() {
                self.context(reason);
            }
        }
        let output = text(specific, "updatedToolOutput");
        if self.event == HookEvent::PostToolUse
            && let Some(output) = output
            && self.outcome.updated_output.is_none()
        {
            self.notice(HookNoticeKind::Rewrote, output);
            self.outcome.updated_output = Some(output.to_owned());
        }
    }

    /// A decisão e o input novo de um `PreToolUse`. O `decision` e o `reason` do topo são a forma
    /// antiga do Claude Code (`block` nega, `approve` deixa).
    fn tool_permission(
        &mut self,
        json: &Map<String, Value>,
        specific: Option<&Map<String, Value>>,
    ) -> bool {
        let decision = text(specific, "permissionDecision")
            .or_else(|| text(Some(json), "decision"))
            .and_then(|decision| match decision {
                "deny" | "block" => Some(Decision::Deny),
                "defer" => Some(Decision::Defer),
                "ask" => Some(Decision::Ask),
                _ => None,
            });
        let refused = self.permission(decision, json, specific);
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
        refused
    }

    /// A decisão de um `PreModelSwitch`: `deny`, `ask` e `defer` no `hookSpecificOutput`, ou o
    /// `decision: "block"` do topo. O Claude Code não tem `defer` nesse evento; no Trama ele mantém
    /// o modelo da thread, como o `ask` (I43).
    fn model_permission(
        &mut self,
        json: &Map<String, Value>,
        specific: Option<&Map<String, Value>>,
    ) -> bool {
        let decision = match text(specific, "permissionDecision") {
            Some("deny") => Some(Decision::Deny),
            Some("defer") => Some(Decision::Defer),
            Some("ask") => Some(Decision::Ask),
            _ => (text(Some(json), "decision") == Some("block")).then_some(Decision::Deny),
        };
        self.permission(decision, json, specific)
    }

    fn permission(
        &mut self,
        decision: Option<Decision>,
        json: &Map<String, Value>,
        specific: Option<&Map<String, Value>>,
    ) -> bool {
        let Some(decision) = decision else {
            return false;
        };
        let reason = text(specific, "permissionDecisionReason")
            .or_else(|| text(Some(json), "reason"))
            .unwrap_or_default();
        self.refuse(decision, reason);
        true
    }

    /// O `decision: "block"` do topo, nos eventos que bloqueiam com ele.
    fn top_decision(&mut self, json: &Map<String, Value>) -> bool {
        if text(Some(json), "decision") != Some("block") {
            return false;
        }
        self.refuse(
            Decision::Deny,
            text(Some(json), "reason").unwrap_or_default(),
        );
        true
    }

    fn refuse(&mut self, decision: Decision, reason: &str) {
        self.notice(HookNoticeKind::Blocked, reason);
        let reason = (self.heard.redact)(reason);
        let refusal = &mut self.outcome.refusal;
        match refusal {
            Some(stronger) if stronger.decision > decision => {}
            Some(same) if same.decision == decision => append(&mut same.reason, &reason),
            weaker => *weaker = Some(Refusal { decision, reason }),
        }
    }

    fn halt(&mut self, reason: &str) {
        self.notice(HookNoticeKind::Stopped, reason);
        let reason = (self.heard.redact)(reason);
        append(self.outcome.halt.get_or_insert_default(), &reason);
    }

    fn context(&mut self, context: &str) {
        let context = self.limited(context);
        self.notice(HookNoticeKind::Context, &context);
        self.outcome.context.push(context);
    }

    /// O texto sem os segredos e dentro do limite.
    fn limited(&self, text: &str) -> String {
        limit::limited(&(self.heard.redact)(text), self.event, self.heard.outputs)
    }

    fn notice(&mut self, kind: HookNoticeKind, text: &str) {
        self.outcome.notices.push(HookNotice {
            event: self.event,
            subject: self.heard.firing.subject.clone(),
            hook: (self.heard.redact)(&self.heard.hook.handler.label()),
            kind,
            text: (self.heard.redact)(text),
        });
    }
}

/// Acrescenta um motivo aos de antes, numa linha própria.
fn append(reasons: &mut String, reason: &str) {
    if reason.is_empty() {
        return;
    }
    if !reasons.is_empty() {
        reasons.push('\n');
    }
    reasons.push_str(reason);
}

/// Confere os tipos dos campos que o Claude Code conhece; um `null` conta como ausente.
fn schema(json: &Map<String, Value>) -> Result<(), String> {
    const FIELDS: [(&str, &str); 7] = [
        ("continue", "bool"),
        ("suppressOutput", "bool"),
        ("stopReason", "texto"),
        ("systemMessage", "texto"),
        ("decision", "texto"),
        ("reason", "texto"),
        ("hookSpecificOutput", "objeto"),
    ];
    let specific = json.get("hookSpecificOutput").and_then(Value::as_object);
    let fields = FIELDS
        .iter()
        .map(|(key, kind)| (json.get(*key), *key, *kind))
        .chain(
            [
                "additionalContext",
                "permissionDecision",
                "permissionDecisionReason",
                "updatedToolOutput",
            ]
            .into_iter()
            .map(|key| {
                (
                    specific.and_then(|specific| specific.get(key)),
                    key,
                    "texto",
                )
            }),
        );
    for (value, key, kind) in fields {
        let Some(value) = value.filter(|value| !value.is_null()) else {
            continue;
        };
        let fits = match kind {
            "bool" => value.is_boolean(),
            "objeto" => value.is_object(),
            _ => value.is_string(),
        };
        if !fits {
            return Err(format!("`{key}` precisa ser {kind}"));
        }
    }
    Ok(())
}

/// O texto da chave do objeto, se ela é um texto.
pub(crate) fn text<'a>(object: Option<&'a Map<String, Value>>, key: &str) -> Option<&'a str> {
    object?.get(key)?.as_str()
}
