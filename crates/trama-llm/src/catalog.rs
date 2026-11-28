//! O catálogo de modelos de um provider: o que cada modelo suporta.
//!
//! O formato é o mesmo para todos os providers. Cada adapter preenche o que a listagem dele
//! informa e deixa o resto no padrão de [`Model::new`].

use std::future::Future;
use std::pin::Pin;

pub use trama_core::Effort;

use crate::{Failure, Thinking};

/// O que [`crate::Provider::models`] devolve: os modelos da listagem, ou a falha dela.
pub type ModelsFuture<'a> = Pin<Box<dyn Future<Output = Result<Vec<Model>, Failure>> + Send + 'a>>;

/// Um modelo do catálogo, com o que ele suporta.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "each flag is one capability the listing reports on its own"
)]
pub struct Model {
    /// Id do modelo no provider, o que vai no request.
    pub id: String,
    /// O nome para mostrar.
    pub display_name: String,
    /// A linha do modelo, quando a listagem informa, como `opus` na Anthropic.
    pub line: Option<String>,
    /// A janela de contexto em tokens, quando a listagem informa.
    pub context_window: Option<u64>,
    /// O limite de tokens da resposta, quando a listagem informa.
    pub max_output_tokens: Option<u32>,
    /// Se a janela de contexto conta a resposta: a entrada cabe só na janela menos o limite de
    /// saída.
    pub output_in_window: bool,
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
    /// Se o modelo aceita tool call livre: as tools custom da `OpenAI`, cujo input é texto e não
    /// JSON, como o patch do `apply_patch` (H12). Como na referência, só os modelos da `OpenAI` e do
    /// `ChatGPT` aceitam.
    pub freeform_tools: bool,
    /// Whether the model reads images in the prompt (L40). The four APIs take images, so it holds
    /// unless the listing says the model reads only text; without it, the runtime sends a note in
    /// place of each image.
    pub images: bool,
}

impl Model {
    /// Um modelo sem nada além do id: sem linha, sem limites conhecidos, com a janela só da entrada, sem
    /// thinking, sem esforço, sem betas e sem tool call livre, na API do provider.
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            display_name: id.clone(),
            id,
            line: None,
            context_window: None,
            max_output_tokens: None,
            output_in_window: false,
            thinking: ThinkingMode::None,
            efforts: Vec::new(),
            default_effort: None,
            can_disable_thinking: false,
            betas: Vec::new(),
            api: None,
            freeform_tools: false,
            images: true,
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
