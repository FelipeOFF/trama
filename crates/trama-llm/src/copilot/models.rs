//! A listagem de modelos do Copilot e a API de cada modelo.

use serde::Deserialize;

use crate::{Api, Effort, Model, ThinkingMode};

/// Um modelo da listagem do Copilot.
#[derive(Debug, Deserialize)]
pub(super) struct Listed {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    capabilities: Capabilities,
    #[serde(default)]
    supported_endpoints: Vec<String>,
    #[serde(default)]
    model_picker_enabled: bool,
    #[serde(default)]
    is_chat_default: bool,
    #[serde(default)]
    policy: Option<Policy>,
}

#[derive(Debug, Default, Deserialize)]
struct Capabilities {
    #[serde(default, rename = "type")]
    kind: Option<String>,
    #[serde(default)]
    limits: Limits,
    #[serde(default)]
    supports: Supports,
}

/// O que o modelo suporta, do raciocínio só o que a referência lê.
#[derive(Debug, Default, Deserialize)]
struct Supports {
    /// Raciocínio com orçamento de tokens.
    #[serde(default)]
    thinking: bool,
    /// Raciocínio adaptativo, guiado pelo esforço.
    #[serde(default)]
    adaptive_thinking: bool,
    #[serde(default)]
    min_thinking_budget: Option<u32>,
    #[serde(default)]
    max_thinking_budget: Option<u32>,
    /// Os níveis de esforço, como a API escreve.
    #[serde(default)]
    reasoning_effort: Vec<String>,
}

/// O menor orçamento de raciocínio que a referência pede.
const MIN_THINKING_BUDGET: u32 = 16_000;

#[derive(Debug, Deserialize)]
struct Policy {
    #[serde(default)]
    state: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Limits {
    #[serde(default)]
    max_context_window_tokens: Option<u64>,
    #[serde(default)]
    max_output_tokens: Option<u32>,
}

/// Os modelos de chat que o seletor do Copilot oferece à conta, com o padrão do Copilot primeiro,
/// como na referência: ficam fora os embeddings, os que o seletor esconde e os que a política da
/// organização desliga.
pub(super) fn chat_models(listed: Vec<Listed>) -> Vec<Model> {
    let mut offered: Vec<Listed> = listed.into_iter().filter(Listed::offered).collect();
    if let Some(default) = offered.iter().position(|model| model.is_chat_default) {
        let model = offered.remove(default);
        offered.insert(0, model);
    }
    offered.into_iter().map(Listed::into_model).collect()
}

impl Listed {
    fn offered(&self) -> bool {
        let enabled = self
            .policy
            .as_ref()
            .is_none_or(|policy| policy.state.as_deref() == Some("enabled"));
        self.model_picker_enabled && self.capabilities.kind.as_deref() == Some("chat") && enabled
    }

    fn into_model(self) -> Model {
        let mut model = Model::new(self.id);
        if let Some(name) = self.name {
            model.display_name = name;
        }
        model.context_window = self.capabilities.limits.max_context_window_tokens;
        model.max_output_tokens = self.capabilities.limits.max_output_tokens;
        // A janela do Copilot é o total da conversa, com a resposta.
        model.output_in_window = true;
        let supports = &self.capabilities.supports;
        model.efforts = supports
            .reasoning_effort
            .iter()
            .filter_map(|level| effort(level))
            .collect();
        model.efforts.sort_unstable();
        model.efforts.dedup();
        model.default_effort = model
            .efforts
            .contains(&Effort::High)
            .then_some(Effort::High);
        model.thinking = if supports.adaptive_thinking {
            ThinkingMode::Adaptive
        } else if supports.thinking {
            ThinkingMode::Budget {
                tokens: budget(supports, model.max_output_tokens),
            }
        } else if !model.efforts.is_empty() {
            ThinkingMode::Adaptive
        } else {
            ThinkingMode::None
        };
        model.api = PREFERENCE
            .iter()
            .find(|(endpoint, _)| self.supported_endpoints.iter().any(|e| e == endpoint))
            .map(|(_, api)| *api);
        model
    }
}

/// Os endpoints que o Trama fala, na ordem em que a referência escolhe quando o modelo anuncia
/// mais de um.
const PREFERENCE: [(&str, Api); 3] = [
    ("/v1/messages", Api::Messages),
    ("/responses", Api::Responses),
    ("/chat/completions", Api::ChatCompletions),
];

/// O orçamento de raciocínio, como na referência: o mínimo do modelo, nunca abaixo de 16 mil, até
/// o máximo do modelo e abaixo do limite de saída.
fn budget(supports: &Supports, max_output_tokens: Option<u32>) -> u32 {
    let floor = supports
        .min_thinking_budget
        .unwrap_or(MIN_THINKING_BUDGET)
        .max(MIN_THINKING_BUDGET);
    let below_output = max_output_tokens.map(|limit| limit.saturating_sub(1));
    [supports.max_thinking_budget, below_output]
        .into_iter()
        .flatten()
        .fold(floor, u32::min)
}

/// Um nível de esforço da listagem; um nível que o Trama não conhece fica de fora.
fn effort(level: &str) -> Option<Effort> {
    [
        Effort::Minimal,
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ]
    .into_iter()
    .find(|effort| effort.as_str() == level)
}
