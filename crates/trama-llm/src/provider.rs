//! O trait de provider e o request que ele recebe.

use serde::{Serialize, Serializer};
use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, Message, ThreadId};

use crate::{Effort, EventStream, ModelsFuture};

/// Um serviço de modelo que responde a um turno.
pub trait Provider: Send + Sync {
    /// Os modelos que o provider oferece, pela listagem dele, com o que cada um suporta.
    fn models(&self) -> ModelsFuture<'_>;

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
///
/// O JSON do request, que dá a estimativa de tokens, leva o que o modelo lê; a thread e a
/// intenção ficam de fora.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Request {
    /// Id do modelo no provider.
    pub model: String,
    /// O system prompt.
    pub system: Option<String>,
    /// As mensagens do transcript, em ordem.
    #[serde(serialize_with = "transcript")]
    pub messages: Vec<Message>,
    /// O limite de tokens da resposta.
    pub max_output_tokens: u32,
    /// O raciocínio que o request pede; o do modelo sai de [`crate::Model::thinking_with`].
    pub thinking: Thinking,
    /// A thread do request. Reaproveita a conexão do provider e vai nos headers que pedem thread.
    #[serde(skip)]
    pub session: Option<ThreadId>,
    /// Para que serve o request.
    #[serde(skip)]
    pub intent: Intent,
}

impl Request {
    /// Um request de conversa, sem system prompt, sem thinking e sem thread.
    pub fn new(model: impl Into<String>, messages: Vec<Message>, max_output_tokens: u32) -> Self {
        Request {
            model: model.into(),
            system: None,
            messages,
            max_output_tokens,
            thinking: Thinking::Off,
            session: None,
            intent: Intent::default(),
        }
    }

    /// A estimativa local dos tokens de entrada, sem falar com o provider: os bytes do JSON do
    /// request divididos por 4, arredondando para cima, como na referência (F12).
    pub fn estimated_input_tokens(&self) -> u64 {
        let bytes = serde_json::to_vec(self).map_or(0, |json| json.len());
        (bytes as u64).div_ceil(4)
    }
}

/// As mensagens no JSON do request: o papel e os blocos de cada uma.
fn transcript<S: Serializer>(messages: &[Message], serializer: S) -> Result<S::Ok, S::Error> {
    #[derive(Serialize)]
    struct Entry<'a> {
        role: &'static str,
        content: &'a [ContentBlock],
    }
    serializer.collect_seq(messages.iter().map(|message| Entry {
        role: message.role.as_str(),
        content: &message.content,
    }))
}

/// O raciocínio que um request pede ao modelo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Thinking {
    /// Sem pedir raciocínio: o request não fala de thinking.
    #[default]
    Off,
    /// Raciocínio com um orçamento fixo de tokens.
    Budget { tokens: u32 },
    /// Raciocínio adaptativo, com o esforço quando há um; sem esforço, vale o padrão do modelo.
    Adaptive { effort: Option<Effort> },
}
