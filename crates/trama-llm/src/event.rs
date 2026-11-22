//! Os eventos do stream e o fim dele.

use std::time::Duration;

use serde_json::Value;
use trama_core::{
    ContentBlock, FailureCategory, NativeCompaction, Reasoning, StopReason, Timestamp, TokenUsage,
};

/// Um evento da resposta de um provider.
///
/// `index` identifica o bloco dentro da mensagem de resposta: os pedaços com o mesmo índice são do
/// mesmo bloco, e os blocos do fim seguem a ordem dos índices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamEvent {
    /// O provider abriu a mensagem de resposta.
    MessageStart {
        /// O id que o provider deu à mensagem.
        id: String,
    },
    /// Um pedaço de texto.
    Text { index: usize, text: String },
    /// Um pedaço do raciocínio do modelo.
    Thinking { index: usize, text: String },
    /// O raciocínio do bloco terminou, com o dado opaco que o provider exige de volta no request
    /// seguinte, como a assinatura da Anthropic. Substitui o que os pedaços montaram.
    ThinkingDone { index: usize, reasoning: Reasoning },
    /// O modelo abriu uma chamada de tool. O input chega depois, aos pedaços.
    ToolUseStart {
        index: usize,
        /// O id da chamada, que o tool result cita.
        id: String,
        name: String,
    },
    /// O input da chamada até aqui, acumulado e fechado como JSON válido; substitui o anterior.
    /// Serve para mostrar o input se formando, não para rodar a tool.
    ToolUseInput { index: usize, input: Value },
    /// A chamada terminou, com o input final.
    ToolUseDone {
        index: usize,
        id: String,
        name: String,
        input: Value,
    },
    /// O provider compactou a entrada e os blocos desta resposta anteriores a `index` (H18).
    /// O bloco volta em [`crate::Request::compacted`] e não entra no conteúdo do fim.
    Compacted {
        index: usize,
        native: NativeCompaction,
    },
    /// O uso de tokens do turno até aqui, com o das tentativas descartadas; substitui o anterior.
    Usage(TokenUsage),
    /// A tentativa falhou com um erro temporário e o request vai ser refeito do zero depois da
    /// espera (F05, F21).
    ///
    /// Descarte os blocos que chegaram desde o início do stream ou desde o aviso anterior: a
    /// resposta da próxima tentativa os substitui. O uso da tentativa descartada continua no uso
    /// do turno, que os próximos [`StreamEvent::Usage`] e o fim já trazem somado (F32). Mostre o
    /// aviso só quando a espera for de 3 s ou mais (F03).
    Retrying {
        /// Quantas vezes o request já foi refeito, contando esta: 1 na primeira.
        attempt: u32,
        /// Quanto o stream espera antes de refazer o request.
        wait: Duration,
        /// A falha da tentativa que vai ser descartada.
        failure: Failure,
        /// O uso que o provider informou na tentativa descartada, só dela, se ele chegou a
        /// informar.
        usage: Option<TokenUsage>,
    },
    /// O fim do stream. É sempre o último evento.
    End(StreamEnd),
}

/// Como o stream terminou, com o que chegou até ali.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEnd {
    pub outcome: Outcome,
    /// Os blocos da resposta, na ordem dos índices: a resposta inteira no fim concluído, o
    /// parcial no cancelado e na falha. Depois de um [`StreamEvent::Retrying`], só os da
    /// tentativa nova.
    pub content: Vec<ContentBlock>,
    /// O uso do turno: o das tentativas descartadas mais o último que o provider informou na
    /// tentativa em curso, se algum foi informado.
    pub usage: Option<TokenUsage>,
    /// O uso de cada tentativa que o provider mediu, na ordem: as descartadas e a última. Uma
    /// tentativa que falhou antes de o provider informar uso fica de fora. A soma é o `usage`.
    pub attempts: Vec<TokenUsage>,
}

/// Um dos três fins do stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// O modelo terminou a resposta.
    Completed {
        /// Por que o modelo parou.
        stop: StopReason,
    },
    /// Quem chamou cancelou.
    Cancelled,
    /// O request falhou.
    Failed(Failure),
}

/// Por que um request falhou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub category: FailureCategory,
    /// O status HTTP, quando a falha veio numa resposta do provider.
    pub status: Option<u16>,
    /// A mensagem do provider, ou o que deu errado na rede ou na leitura. É o `error_details` do
    /// hook `StopFailure`.
    pub message: String,
    /// O `retry-after` da resposta, quando veio como inteiro de segundos.
    pub retry_after: Option<Duration>,
    /// Quando o limite de uso volta, se o `retry-after` passou do corte da política (F04). O
    /// runtime põe o turno em `waiting` até lá.
    pub resume_at: Option<Timestamp>,
}

impl Failure {
    /// Uma falha sem `retry-after` nem instante de volta.
    pub fn new(category: FailureCategory, status: Option<u16>, message: impl Into<String>) -> Self {
        Self {
            category,
            status,
            message: message.into(),
            retry_after: None,
            resume_at: None,
        }
    }

    /// O texto de exibição da falha, como no Claude Code: `API Error: 529 Overloaded`, ou sem o
    /// status quando a falha não veio numa resposta. É o `last_assistant_message` do hook
    /// `StopFailure`.
    pub fn api_error(&self) -> String {
        match self.status {
            Some(status) => format!("API Error: {status} {}", self.message),
            None => format!("API Error: {}", self.message),
        }
    }
}
