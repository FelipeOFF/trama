//! O catálogo de modelos de um provider: o que cada modelo suporta.
//!
//! O formato é o mesmo para todos os providers. Cada adapter preenche o que a listagem dele
//! informa e deixa o resto no padrão de [`Model::new`].

use std::future::Future;
use std::pin::Pin;

use serde::Serialize;

use crate::{Failure, Thinking};

/// O que [`crate::Provider::models`] devolve: os modelos da listagem, ou a falha dela.
pub type ModelsFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<Model>, Failure>> + Send + 'a>>;

/// Um modelo do catálogo, com o que ele suporta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    /// Id do modelo no provider, o que vai no request.
    pub id: String,
    /// O nome para mostrar.
    pub display_name: String,
    /// A janela de contexto em tokens, quando a listagem informa.
    pub context_window: Option<u64>,
    /// O limite de tokens da resposta, quando a listagem informa.
    pub max_output_tokens: Option<u32>,
    /// Como o modelo pensa.
    pub thinking: ThinkingMode,
    /// Os níveis de esforço que o modelo aceita, do menor ao maior.
    pub efforts: Vec<Effort>,
    /// O esforço que o request leva quando quem chama não escolhe um. `None` deixa a escolha com
    /// o provider.
    pub default_effort: Option<Effort>,
    /// Se o request pode pedir para o modelo não raciocinar, como o esforço `none` da `OpenAI`.
    pub can_disable_thinking: bool,
    /// Os betas que vão no request do modelo, como os `anthropic-beta` da Anthropic.
    pub betas: Vec<String>,
    /// A API do modelo, nos providers que escolhem a API por modelo (Copilot, `OpenCode`). `None`
    /// é a API do próprio provider.
    pub api: Option<Api>,
}

impl Model {
    /// Um modelo sem nada além do id: sem limites conhecidos, sem thinking, sem esforço e sem
    /// betas, na API do provider.
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            display_name: id.clone(),
            id,
            context_window: None,
            max_output_tokens: None,
            thinking: ThinkingMode::None,
            efforts: Vec::new(),
            default_effort: None,
            can_disable_thinking: false,
            betas: Vec::new(),
            api: None,
        }
    }

    /// O thinking do request com o raciocínio desligado: o pedido para não raciocinar, no modelo
    /// que aceita; senão, o request não fala de thinking.
    pub const fn thinking_off(&self) -> Thinking {
        if self.can_disable_thinking {
            Thinking::Disabled
        } else {
            Thinking::Unrequested
        }
    }

    /// O thinking do request para este modelo, no modo que ele anuncia. O esforço só vale num
    /// modelo adaptativo e só quando o modelo aceita o nível; senão vai o
    /// [`Model::default_effort`], e, sem ele, o provider escolhe.
    pub fn thinking_with(&self, effort: Option<Effort>) -> Thinking {
        match self.thinking {
            ThinkingMode::None => Thinking::Unrequested,
            ThinkingMode::Budget { tokens } => Thinking::Budget { tokens },
            ThinkingMode::Adaptive => Thinking::Adaptive {
                effort: effort
                    .filter(|effort| self.efforts.contains(effort))
                    .or(self.default_effort),
            },
        }
    }
}

/// Como um modelo pensa, pelo que ele anuncia (F24).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThinkingMode {
    /// Sem thinking: o request vai sem pedir raciocínio.
    None,
    /// Thinking com um orçamento fixo de tokens.
    Budget { tokens: u32 },
    /// Thinking adaptativo: o modelo decide quanto pensar, guiado pelo esforço.
    Adaptive,
}

/// O nível de esforço de um modelo adaptativo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    /// O menor, abaixo de `Low`: o `MINIMAL` do Gemini.
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}

impl Effort {
    /// O nome do nível, como ele vai no request.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Minimal => "minimal",
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
            Self::XHigh => "xhigh",
            Self::Max => "max",
        }
    }
}

/// As APIs de modelo que os adapters falam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Api {
    /// A Messages da Anthropic.
    Messages,
    /// A Responses da `OpenAI`.
    Responses,
    /// A Chat Completions da `OpenAI` e dos compatíveis.
    ChatCompletions,
    /// O `generateContent` do Gemini.
    Gemini,
}
