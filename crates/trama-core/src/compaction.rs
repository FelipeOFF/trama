//! A compactação da thread (H18, H27): o marcador que troca o começo da thread, no que o provider
//! recebe, por uma versão menor. O transcript guardado não muda.

use serde::{Deserialize, Serialize};

use crate::evolution::{Evolving, Step};
use crate::{CompactionId, MessageId, ThreadId, Timestamp, TurnId};

/// O começo da conversa compactado pelo próprio provider, no formato da API que o produziu. Volta
/// no request seguinte no lugar das mensagens que ele resume.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "api", rename_all = "snake_case")]
pub enum NativeCompaction {
    /// O bloco `compaction` da Messages API da Anthropic, com o resumo que ela escreveu.
    Anthropic { content: String },
    /// O item `compaction` da Responses API, cifrado: só a própria API o lê.
    Responses {
        /// O id do item, quando a API deu um.
        id: Option<String>,
        encrypted_content: String,
    },
}

/// Uma tool call que o Jev tirou da thread, junto com o resultado dela.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemovedCall {
    pub tool_use_id: String,
    /// O nome da tool.
    pub tool: String,
}

/// Uma tool call que o Jev deixou na thread com o resultado truncado.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TruncatedCall {
    pub tool_use_id: String,
    /// O nome da tool.
    pub tool: String,
    /// O resultado como o request o leva: a cabeça do original e a nota do corte.
    pub content: String,
}

/// O que um marcador põe no lugar do começo da thread.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum CompactionContent {
    /// O resumo que o modelo escreveu, nos providers sem compactação nativa.
    Summary { text: String },
    /// A compactação nativa do provider.
    Native {
        native: NativeCompaction,
        /// Quantos blocos iniciais da resposta seguinte a `through` também foram compactados.
        /// Zero nos marcadores antigos e quando o bloco nativo abre a resposta.
        #[serde(default)]
        response_prefix: usize,
    },
    /// O fast-jev-compaction (H25): as mensagens até o marcador ficam literais, menos as tool
    /// calls que o Jev tirou e os resultados que ele truncou.
    Jev {
        removed: Vec<RemovedCall>,
        truncated: Vec<TruncatedCall>,
    },
    /// Soft compaction (#168): the messages through the marker stay literal, and the old tool
    /// results it trimmed keep only their head. No model wrote it.
    Soft { truncated: Vec<TruncatedCall> },
}

impl CompactionContent {
    /// Como a thread foi compactada.
    pub const fn method(&self) -> CompactionMethod {
        match self {
            Self::Summary { .. } => CompactionMethod::Summary,
            Self::Native {
                native: NativeCompaction::Anthropic { .. },
                ..
            } => CompactionMethod::Anthropic,
            Self::Native {
                native: NativeCompaction::Responses { .. },
                ..
            } => CompactionMethod::Responses,
            Self::Jev { .. } => CompactionMethod::Jev,
            Self::Soft { .. } => CompactionMethod::Soft,
        }
    }

    /// O resumo em texto, quando ele pode ser lido: o do resumo e o da Anthropic. O item da
    /// Responses é cifrado, e o Jev não resume.
    pub fn readable_summary(&self) -> Option<&str> {
        match self {
            Self::Summary { text }
            | Self::Native {
                native: NativeCompaction::Anthropic { content: text },
                ..
            } => Some(text),
            Self::Native {
                native: NativeCompaction::Responses { .. },
                ..
            }
            | Self::Jev { .. }
            | Self::Soft { .. } => None,
        }
    }

    /// Quantos blocos da resposta após `through` também são substituídos pelo marcador.
    pub const fn response_prefix(&self) -> usize {
        match self {
            Self::Native {
                response_prefix, ..
            } => *response_prefix,
            Self::Summary { .. } | Self::Jev { .. } | Self::Soft { .. } => 0,
        }
    }
}

/// Versões: a v2 guarda o `response_prefix` da compactação nativa; a v3 aceita o marcador do Jev.
/// Nada muda no JSON das anteriores: a v3 sobe para um binário que não conhece o Jev recusar o
/// marcador como mais novo, em vez de lê-lo como inválido.
///
/// Version 4 accepts the soft compaction marker (#168), for the same reason as version 3.
impl Evolving for CompactionContent {
    const KIND: &'static str = "compaction_content";
    const CURRENT: u32 = 4;
    const STEPS: &'static [Step] = &[
        Step {
            from: 1,
            evolve: Ok,
        },
        Step {
            from: 2,
            evolve: Ok,
        },
        Step {
            from: 3,
            evolve: Ok,
        },
    ];
}

/// Como uma compactação foi feita.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CompactionMethod {
    /// O resumo escrito pelo modelo, nos providers sem compactação nativa.
    Summary,
    /// A compactação nativa da Messages API da Anthropic.
    Anthropic,
    /// A compactação nativa da Responses API da `OpenAI`.
    Responses,
    /// O fast-jev-compaction, que tira da thread as tool calls que não importam mais.
    Jev,
    /// Soft compaction, which trims old tool results without asking a model (#168).
    Soft,
}

impl CompactionMethod {
    /// O nome do método, como ele aparece no transcript.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Summary => "summary",
            Self::Anthropic => "anthropic",
            Self::Responses => "responses",
            Self::Jev => "jev",
            Self::Soft => "soft",
        }
    }
}

/// O marcador de uma compactação, gravado no turno em que ela aconteceu (H27).
///
/// Os requests seguintes trocam as mensagens da thread até [`Compaction::through`], inclusive,
/// pelo [`Compaction::content`], que também pode cobrir o começo da resposta seguinte.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Compaction {
    pub id: CompactionId,
    pub thread_id: ThreadId,
    /// O turno em que a compactação aconteceu.
    pub turn_id: TurnId,
    /// A última mensagem que a compactação troca. Pode ser de um turno anterior.
    pub through: MessageId,
    pub content: CompactionContent,
    pub created_at: Timestamp,
}

#[cfg(test)]
#[path = "compaction_tests.rs"]
mod tests;
