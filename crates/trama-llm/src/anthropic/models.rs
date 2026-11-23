//! A listagem de modelos da Anthropic (`/v1/models`) e o que cada modelo suporta.

use serde::Deserialize;

use crate::{Effort, Model, ThinkingMode};

/// O orçamento de thinking de um modelo que pensa sem ser adaptativo (F24).
const THINKING_BUDGET: u32 = 4096;

const FAST_MODE: &str = "fast-mode-2026-02-01";
const COMPACT: &str = "compact-2026-01-12";
const THINKING_BINDING: &str = "thinking-binding-controls-2026-08-01";

/// Os betas de cada id de modelo, fixos como na referência (F13). É também o catálogo embutido
/// da Anthropic, que os preços embutidos cobrem.
pub const BETAS: [(&str, &[&str]); 16] = [
    ("claude-opus-5", &[FAST_MODE, COMPACT]),
    ("claude-opus-4-8", &[FAST_MODE, COMPACT]),
    ("claude-opus-5-5", &[FAST_MODE, COMPACT, THINKING_BINDING]),
    ("claude-fable-5-2", &[FAST_MODE, COMPACT, THINKING_BINDING]),
    ("claude-mythos-5-2", &[FAST_MODE, COMPACT, THINKING_BINDING]),
    ("claude-fable-5-1", &[COMPACT, THINKING_BINDING]),
    ("claude-haiku-5-5", &[COMPACT, THINKING_BINDING]),
    ("claude-sonnet-5-5", &[COMPACT, THINKING_BINDING]),
    ("claude-fable-5", &[COMPACT]),
    ("claude-mythos-5", &[COMPACT]),
    ("claude-mythos-5-1", &[COMPACT]),
    ("claude-mythos-preview", &[COMPACT]),
    ("claude-opus-4-7", &[COMPACT]),
    ("claude-opus-4-6", &[COMPACT]),
    ("claude-sonnet-5", &[COMPACT]),
    ("claude-sonnet-4-6", &[COMPACT]),
];

/// Os betas de um id de modelo, fixos como na referência (F13). Id fora da tabela não tem beta.
pub(super) fn betas(model: &str) -> &'static [&'static str] {
    BETAS
        .iter()
        .find(|(id, _)| *id == model)
        .map_or(&[], |(_, betas)| *betas)
}

/// Um modelo como a listagem o descreve. Modelos antigos vêm sem limites e sem capabilities.
#[derive(Debug, Deserialize)]
pub(super) struct Listed {
    id: String,
    #[serde(default)]
    display_name: Option<String>,
    /// A linha do modelo, como `opus`; `null` num modelo fora de linha.
    #[serde(default)]
    line: Option<String>,
    #[serde(default)]
    max_input_tokens: Option<u64>,
    #[serde(default)]
    max_tokens: Option<u32>,
    #[serde(default)]
    capabilities: Capabilities,
}

#[derive(Debug, Default, Deserialize)]
struct Capabilities {
    #[serde(default)]
    thinking: Thinking,
    #[serde(default)]
    effort: Efforts,
}

#[derive(Debug, Default, Deserialize)]
struct Thinking {
    #[serde(default)]
    supported: bool,
    #[serde(default)]
    types: ThinkingTypes,
}

#[derive(Debug, Default, Deserialize)]
struct ThinkingTypes {
    #[serde(default)]
    adaptive: Support,
}

#[derive(Debug, Default, Deserialize)]
struct Efforts {
    #[serde(default)]
    low: Support,
    #[serde(default)]
    medium: Support,
    #[serde(default)]
    high: Support,
    #[serde(default)]
    xhigh: Support,
    #[serde(default)]
    max: Support,
}

#[derive(Debug, Default, Deserialize)]
struct Support {
    #[serde(default)]
    supported: bool,
}

impl Listed {
    /// O modelo do catálogo: adaptativo quando o modelo anuncia, senão com orçamento quando
    /// anuncia thinking, senão sem thinking; os níveis de esforço que ele aceita, em ordem.
    pub(super) fn into_model(self) -> Model {
        let capabilities = self.capabilities;
        let thinking = if capabilities.thinking.types.adaptive.supported {
            ThinkingMode::Adaptive
        } else if capabilities.thinking.supported {
            ThinkingMode::Budget {
                tokens: THINKING_BUDGET,
            }
        } else {
            ThinkingMode::None
        };
        let effort = &capabilities.effort;
        let levels = [
            (Effort::Low, &effort.low),
            (Effort::Medium, &effort.medium),
            (Effort::High, &effort.high),
            (Effort::XHigh, &effort.xhigh),
            (Effort::Max, &effort.max),
        ];
        let efforts = levels
            .into_iter()
            .filter(|(_, support)| support.supported)
            .map(|(level, _)| level)
            .collect();
        Model {
            display_name: self.display_name.unwrap_or_else(|| self.id.clone()),
            line: self.line,
            context_window: self.max_input_tokens,
            max_output_tokens: self.max_tokens,
            thinking,
            efforts,
            betas: betas(&self.id)
                .iter()
                .map(|&beta| beta.to_owned())
                .collect(),
            ..Model::new(self.id)
        }
    }
}
