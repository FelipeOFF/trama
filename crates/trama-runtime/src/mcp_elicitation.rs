//! A elicitation dos servidores MCP no turno de provider (I32, I37, I40 do grill do M4b).
//!
//! Enquanto uma rodada anda, a pergunta de um servidor da thread passa pelos hooks e por quem lê
//! o turno:
//!
//! 1. o `Elicitation` dispara antes, com o nome do servidor no matcher, e pode responder no lugar
//!    da pessoa (`accept`, com o `content`, ou `cancel`) ou recusar (`decline`, `decision:
//!    "block"` ou exit 2); a recusa de um hook vence a resposta de outro;
//! 2. sem resposta dos hooks, a pergunta chega a quem lê o turno em
//!    [`TurnEvent::McpElicitation`], e o `Notification` dispara junto, com `elicitation_dialog`
//!    num formulário e `elicitation_url_dialog` numa página, como no Claude Code (I67);
//!    uma pergunta que ninguém responde vai ao servidor como `decline` quando o último clone dela
//!    sai de cena, e o cancelamento do turno responde `cancel`;
//! 3. o `ElicitationResult` dispara com a resposta da pessoa e pode trocá-la, como o
//!    `Elicitation`.
//!
//! Fora de uma rodada, ninguém responde, e a pergunta vai como `decline`.

use std::sync::Arc;

use serde_json::{Map, Value};
use tokio::sync::{mpsc, oneshot};
use trama_acp::{ElicitationAnswer, ElicitationMode};
use trama_core::HookEvent;
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;
use trama_mcp::{Elicitation, ElicitationKind, ElicitationReply, Elicited, Elicitor};

use crate::TurnEvent;
use crate::hook_mcp::HookMcp;
use crate::hooks::Hooks;
use crate::ipc::{Answer, Remote, Waiting};
use crate::round::TurnContext;

/// O `notification_type` do `Notification` de uma elicitation de formulário (I37).
const DIALOG: &str = "elicitation_dialog";

/// O `notification_type` do `Notification` de uma elicitation por página (I67).
const URL_DIALOG: &str = "elicitation_url_dialog";

/// Uma pergunta de um servidor MCP no meio do turno, à espera da resposta de quem lê o turno.
#[derive(Debug, Clone)]
pub struct McpElicitationPrompt {
    server: String,
    message: String,
    mode: ElicitationMode,
    /// A resposta que a pergunta ainda espera; o último clone que sai responde `decline`.
    reply: Arc<Waiting<ElicitationAnswer>>,
}

/// A question of an MCP server that the handle does not keep open: it answers while some prompt
/// of the question lives (#138).
#[derive(Debug, Clone)]
pub struct WeakMcpElicitation {
    server: String,
    message: String,
    mode: ElicitationMode,
    reply: std::sync::Weak<Waiting<ElicitationAnswer>>,
}

impl WeakMcpElicitation {
    pub(crate) fn upgrade(&self) -> Option<McpElicitationPrompt> {
        Some(McpElicitationPrompt {
            server: self.server.clone(),
            message: self.message.clone(),
            mode: self.mode.clone(),
            reply: self.reply.upgrade()?,
        })
    }
}

impl McpElicitationPrompt {
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.reply).addr()
    }

    /// What fires when the question gets its answer, from any clone, or no clone is left.
    pub(crate) fn answered(&self) -> CancellationToken {
        self.reply.settled()
    }

    /// A handle that does not keep the question open (#138).
    pub(crate) fn downgrade(&self) -> WeakMcpElicitation {
        WeakMcpElicitation {
            server: self.server.clone(),
            message: self.message.clone(),
            mode: self.mode.clone(),
            reply: Arc::downgrade(&self.reply),
        }
    }

    /// O servidor que pergunta, pelo nome com que conecta.
    pub fn server(&self) -> &str {
        &self.server
    }

    /// O que o servidor pergunta.
    pub fn message(&self) -> &str {
        &self.message
    }

    /// A pergunta: um formulário ou uma página.
    pub const fn mode(&self) -> &ElicitationMode {
        &self.mode
    }

    /// Se a pergunta ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.reply.is_pending()
    }

    /// The question of the app's turn, as a client of its socket rebuilds it (#139): the answer
    /// goes to the app.
    pub(crate) fn remote(
        server: String,
        message: String,
        mode: ElicitationMode,
        remote: Remote,
    ) -> Self {
        Self {
            server,
            message,
            mode,
            reply: Arc::new(Waiting::app(
                remote,
                |answer| Answer::Elicitation { answer },
                || ElicitationAnswer::Decline,
            )),
        }
    }

    /// Manda a resposta ao servidor. Devolve se a pergunta ainda esperava por ela.
    pub fn answer(&self, answer: ElicitationAnswer) -> bool {
        self.reply.send(answer)
    }

    /// Before replying, get the CLI's receipt if it owns the request.
    pub fn answer_receipt(&self) -> Option<crate::ipc::AnswerReceipt> {
        self.reply.receipt()
    }
}

impl PartialEq for McpElicitationPrompt {
    fn eq(&self, other: &Self) -> bool {
        (&self.server, &self.message, &self.mode) == (&other.server, &other.message, &other.mode)
    }
}

impl Eq for McpElicitationPrompt {}

/// Quem responde às perguntas dos servidores durante uma rodada.
#[derive(Clone)]
pub struct TurnElicitor(Arc<Asking>);

struct Asking {
    hooks: Option<Hooks>,
    mcp: HookMcp,
    events: mpsc::UnboundedSender<TurnEvent>,
    cancel: CancellationToken,
}

/// Passa a responder às perguntas dos servidores da thread pela rodada, enquanto o guarda viver.
/// `None` sem servidores.
pub fn answer(context: &TurnContext) -> Option<trama_mcp::Answering> {
    let servers = context.mcp.servers()?;
    let elicitor = TurnElicitor(Arc::new(Asking {
        hooks: context.turn_hooks(),
        mcp: context.mcp.clone(),
        events: context.events.clone(),
        cancel: context.cancel.clone(),
    }));
    Some(servers.answer_with(Arc::new(elicitor)))
}

impl Elicitor for TurnElicitor {
    fn elicit(&self, elicitation: Elicitation) -> Elicited {
        let asking = Arc::clone(&self.0);
        Box::pin(async move { asking.ask(elicitation).await })
    }
}

impl Asking {
    async fn ask(&self, elicitation: Elicitation) -> ElicitationReply {
        let before = self
            .fire(&elicitation, HookEvent::Elicitation, Map::new())
            .await;
        if let Some(reply) = before.as_ref().and_then(decided) {
            return reply;
        }
        let ((), answer) = tokio::join!(self.notify(&elicitation), self.person(&elicitation));
        let after = self
            .fire(
                &elicitation,
                HookEvent::ElicitationResult,
                answered(&answer),
            )
            .await;
        after.as_ref().and_then(decided).unwrap_or(answer)
    }

    /// Mostra a pergunta a quem lê o turno e espera a resposta.
    async fn person(&self, elicitation: &Elicitation) -> ElicitationReply {
        let (sender, receiver) = oneshot::channel();
        let prompt = McpElicitationPrompt {
            server: elicitation.server.clone(),
            message: elicitation.message.clone(),
            mode: mode(&elicitation.kind),
            reply: Arc::new(Waiting::here(sender, || ElicitationAnswer::Decline)),
        };
        // The question no longer waits once the turn stops asking it, even while its reader
        // still holds the prompt.
        let _settle_on_drop = prompt.answered().drop_guard();
        let _ = self.events.send(TurnEvent::McpElicitation(prompt));
        tokio::select! {
            biased;
            () = self.cancel.cancelled() => ElicitationReply::Cancel,
            answer = receiver => reply(answer.unwrap_or(ElicitationAnswer::Decline)),
        }
    }

    /// Dispara o `Notification` da pergunta mostrada.
    async fn notify(&self, elicitation: &Elicitation) {
        let Some(hooks) = &self.hooks else {
            return;
        };
        let mut fields = Map::new();
        fields.insert("message".to_owned(), elicitation.message.clone().into());
        fields.insert(
            "title".to_owned(),
            format!("O servidor MCP `{}` pede uma resposta", elicitation.server).into(),
        );
        let dialog = match elicitation.kind {
            ElicitationKind::Form { .. } => DIALOG,
            ElicitationKind::Url { .. } => URL_DIALOG,
        };
        fields.insert("notification_type".to_owned(), dialog.into());
        let firing = Firing {
            event: HookEvent::Notification,
            subject: Some(dialog.to_owned()),
            aliases: Vec::new(),
            fields,
        };
        hooks.fire(&firing, &self.cancel).await;
    }

    /// Dispara o evento da pergunta, com os campos dela e os `extra`. `None` sem hooks.
    async fn fire(
        &self,
        elicitation: &Elicitation,
        event: HookEvent,
        extra: Map<String, Value>,
    ) -> Option<Outcome> {
        let hooks = self.hooks.as_ref()?;
        let mut fields = Map::new();
        fields.insert(
            "mcp_server_name".to_owned(),
            elicitation.server.clone().into(),
        );
        if event == HookEvent::Elicitation {
            fields.insert("message".to_owned(), elicitation.message.clone().into());
        }
        match &elicitation.kind {
            ElicitationKind::Form { schema } => {
                fields.insert("mode".to_owned(), "form".into());
                if event == HookEvent::Elicitation {
                    fields.insert("requested_schema".to_owned(), schema.clone());
                }
            }
            ElicitationKind::Url {
                url,
                elicitation_id,
            } => {
                fields.insert("mode".to_owned(), "url".into());
                if event == HookEvent::Elicitation {
                    fields.insert("url".to_owned(), url.clone().into());
                }
                fields.insert("elicitation_id".to_owned(), elicitation_id.clone().into());
            }
        }
        fields.extend(extra);
        let firing = Firing {
            event,
            subject: Some(elicitation.server.clone()),
            aliases: self.mcp.server_aliases(&elicitation.server),
            fields,
        };
        Some(hooks.fire(&firing, &self.cancel).await)
    }
}

/// O que os hooks decidiram da pergunta: a recusa de um vence a resposta de outro; entre as
/// respostas, vale a do primeiro hook, na ordem da declaração.
fn decided(outcome: &Outcome) -> Option<ElicitationReply> {
    if outcome.refusal.is_some() {
        return Some(ElicitationReply::Decline);
    }
    let replies: Vec<ElicitationReply> = outcome.specific.iter().filter_map(of_hook).collect();
    if replies.contains(&ElicitationReply::Decline) {
        return Some(ElicitationReply::Decline);
    }
    replies.into_iter().next()
}

/// A resposta do `hookSpecificOutput` de um hook, se ele deu uma.
fn of_hook(specific: &Map<String, Value>) -> Option<ElicitationReply> {
    match specific.get("action")?.as_str()? {
        "accept" => Some(ElicitationReply::Accept(
            specific.get("content").and_then(Value::as_object).cloned(),
        )),
        "decline" => Some(ElicitationReply::Decline),
        "cancel" => Some(ElicitationReply::Cancel),
        _ => None,
    }
}

/// Os campos do `ElicitationResult` com a resposta: o `action` e, num `accept`, o `content`.
fn answered(reply: &ElicitationReply) -> Map<String, Value> {
    let mut fields = Map::new();
    let action = match reply {
        ElicitationReply::Accept(content) => {
            if let Some(content) = content {
                fields.insert("content".to_owned(), Value::Object(content.clone()));
            }
            "accept"
        }
        ElicitationReply::Decline => "decline",
        ElicitationReply::Cancel => "cancel",
    };
    fields.insert("action".to_owned(), action.into());
    fields
}

fn mode(kind: &ElicitationKind) -> ElicitationMode {
    match kind {
        ElicitationKind::Form { schema } => ElicitationMode::Form {
            schema: schema.clone(),
        },
        ElicitationKind::Url {
            url,
            elicitation_id,
        } => ElicitationMode::Url {
            elicitation_id: elicitation_id.clone(),
            url: url.clone(),
        },
    }
}

fn reply(answer: ElicitationAnswer) -> ElicitationReply {
    match answer {
        ElicitationAnswer::Accept(content) => ElicitationReply::Accept(content),
        ElicitationAnswer::Decline => ElicitationReply::Decline,
        ElicitationAnswer::Cancel => ElicitationReply::Cancel,
    }
}
