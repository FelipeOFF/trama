//! As elicitations dos servidores MCP (I32, I37): no meio de uma chamada, um servidor pede uma
//! resposta à pessoa, por um formulário ou por uma página.
//!
//! A pergunta chega pelos dois caminhos do protocolo, o pedido `elicitation/create` de um
//! servidor da era do `initialize` e o `input_required` da revisão 2026-07-28, em que a chamada é
//! repetida com as respostas, e vai a quem responde pelos servidores
//! ([`Servers::answer_with`](crate::Servers::answer_with)). Sem ninguém para responder, a
//! pergunta é recusada com `decline`.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rmcp::model::{ElicitRequestParams, ElicitResult, ElicitationAction};
use serde_json::{Map, Value};

/// Uma pergunta de um servidor MCP à pessoa.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Elicitation {
    /// O servidor que pergunta, pelo nome com que conecta.
    pub server: String,
    /// O que o servidor pergunta, para a pessoa ler.
    pub message: String,
    pub kind: ElicitationKind,
}

/// Como a pessoa responde.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitationKind {
    /// Um formulário, com o JSON Schema dos campos.
    Form { schema: Value },
    /// Uma página que a pessoa abre, com o id que o servidor deu à pergunta; vazio na revisão
    /// 2026-07-28, que tirou o id.
    Url { url: String, elicitation_id: String },
}

/// A resposta à pergunta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ElicitationReply {
    /// A pessoa respondeu: os campos do formulário, ou nada numa página.
    Accept(Option<Map<String, Value>>),
    /// A pessoa recusou.
    Decline,
    /// A pessoa fechou a pergunta sem responder.
    Cancel,
}

/// A resposta que ainda vai chegar.
pub type Elicited = Pin<Box<dyn Future<Output = ElicitationReply> + Send>>;

/// Quem responde às perguntas dos servidores.
pub trait Elicitor: Send + Sync {
    fn elicit(&self, elicitation: Elicitation) -> Elicited;
}

/// Quem responde agora às perguntas dos servidores de uma thread; ninguém, de começo.
#[derive(Clone, Default)]
pub struct Answerers(Arc<Mutex<Option<Arc<dyn Elicitor>>>>);

impl std::fmt::Debug for Answerers {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Answerers")
    }
}

impl Answerers {
    /// Passa a responder com `elicitor` enquanto o guarda viver.
    pub fn answer_with(&self, elicitor: Arc<dyn Elicitor>) -> Answering {
        *self.lock() = Some(Arc::clone(&elicitor));
        Answering {
            answerers: self.clone(),
            elicitor,
        }
    }

    /// A resposta do servidor `server` à pergunta, de quem responde agora, ou `decline` sem
    /// ninguém, ou numa pergunta de um tipo que o Trama não conhece.
    pub async fn answer(&self, server: &str, params: ElicitRequestParams) -> ElicitResult {
        let elicitor = self.lock().clone();
        let reply = match (elicitor, elicitation(server, params)) {
            (Some(elicitor), Some(elicitation)) => elicitor.elicit(elicitation).await,
            _ => ElicitationReply::Decline,
        };
        result(reply)
    }

    fn lock(&self) -> MutexGuard<'_, Option<Arc<dyn Elicitor>>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Enquanto vive, quem passou a responder responde; largado, ninguém responde, a não ser que outro
/// já tenha tomado o lugar.
#[must_use = "quem responde sai quando o guarda é largado"]
pub struct Answering {
    answerers: Answerers,
    elicitor: Arc<dyn Elicitor>,
}

impl std::fmt::Debug for Answering {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Answering")
    }
}

impl Drop for Answering {
    fn drop(&mut self) {
        let mut current = self.answerers.lock();
        if current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &self.elicitor))
        {
            *current = None;
        }
    }
}

/// A pergunta como o Trama a mostra, ou `None` num tipo que ele não conhece.
fn elicitation(server: &str, params: ElicitRequestParams) -> Option<Elicitation> {
    let (message, kind) = match params {
        ElicitRequestParams::FormElicitationParams {
            message,
            requested_schema,
            ..
        } => (
            message,
            ElicitationKind::Form {
                schema: serde_json::to_value(requested_schema).unwrap_or_default(),
            },
        ),
        ElicitRequestParams::UrlElicitationParams {
            message,
            url,
            elicitation_id,
            ..
        } => (
            message,
            ElicitationKind::Url {
                url,
                elicitation_id,
            },
        ),
        _ => return None,
    };
    Some(Elicitation {
        server: server.to_owned(),
        message,
        kind,
    })
}

/// A resposta como vai ao servidor.
fn result(reply: ElicitationReply) -> ElicitResult {
    match reply {
        ElicitationReply::Accept(Some(content)) => {
            ElicitResult::new(ElicitationAction::Accept).with_content(Value::Object(content))
        }
        ElicitationReply::Accept(None) => ElicitResult::new(ElicitationAction::Accept),
        ElicitationReply::Decline => ElicitResult::new(ElicitationAction::Decline),
        ElicitationReply::Cancel => ElicitResult::new(ElicitationAction::Cancel),
    }
}
