//! Os eventos do stream e o fim dele.

use serde_json::Value;
use trama_core::{ContentBlock, FailureCategory, Reasoning, StopReason, TokenUsage};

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
    /// O uso de tokens até aqui; substitui o anterior.
    Usage(TokenUsage),
    /// O fim do stream. É sempre o último evento.
    End(StreamEnd),
}

/// Como o stream terminou, com o que chegou até ali.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamEnd {
    pub outcome: Outcome,
    /// Os blocos da resposta, na ordem dos índices: a resposta inteira no fim concluído, o
    /// parcial no cancelado e na falha.
    pub content: Vec<ContentBlock>,
    /// O último uso que o provider informou, se informou algum.
    pub usage: Option<TokenUsage>,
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
    /// A mensagem do provider, ou o que deu errado na rede ou na leitura.
    pub message: String,
}
