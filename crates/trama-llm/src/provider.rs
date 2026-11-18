//! O trait de provider e o request que ele recebe.

use tokio_util::sync::CancellationToken;
use trama_core::{Message, ThreadId};

use crate::EventStream;

/// Um serviço de modelo que responde a um turno.
pub trait Provider: Send + Sync {
    /// Manda o request ao provider e devolve a resposta aos pedaços.
    ///
    /// Nada falha aqui: erros de rede, de status ou de leitura chegam no fim do stream, como
    /// falha, depois das repetições que a política de retry fizer. Quando `cancel` dispara,
    /// inclusive durante a espera de uma repetição, o stream descarta a conexão e termina como
    /// cancelado.
    ///
    /// Precisa ser chamado dentro de um runtime tokio.
    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream;
}

/// Para que serve um request.
///
/// Nos providers que têm WebSocket ou headers de intenção, decide se o WebSocket é pulado e o que
/// vai nesses headers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Intent {
    /// Um turno da conversa com o agente.
    #[default]
    Conversation,
    /// O resumo de uma thread.
    Summary,
    /// A mensagem de um commit.
    CommitMessage,
}

/// O que um provider recebe para responder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    /// Id do modelo no provider.
    pub model: String,
    /// O system prompt.
    pub system: Option<String>,
    /// As mensagens do transcript, em ordem.
    pub messages: Vec<Message>,
    /// O limite de tokens da resposta.
    pub max_output_tokens: u32,
    /// A thread do request. Reaproveita a conexão do provider e vai nos headers que pedem thread.
    pub session: Option<ThreadId>,
    /// Para que serve o request.
    pub intent: Intent,
}

impl Request {
    /// Um request de conversa, sem system prompt e sem thread.
    pub fn new(model: impl Into<String>, messages: Vec<Message>, max_output_tokens: u32) -> Self {
        Request {
            model: model.into(),
            system: None,
            messages,
            max_output_tokens,
            session: None,
            intent: Intent::default(),
        }
    }
}
