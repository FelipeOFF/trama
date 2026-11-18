//! A listagem de modelos do Copilot e a API de cada modelo.

use serde::Deserialize;

use crate::{Api, Model};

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
}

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
