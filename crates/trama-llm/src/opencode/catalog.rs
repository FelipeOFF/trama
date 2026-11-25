//! O catálogo de metadados do `OpenCode`: o que cada modelo listado suporta e a API dele, pelo
//! pacote do AI SDK que o catálogo indica, como na referência.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;
use trama_core::FailureCategory;

use super::Plan;
use crate::{Api, Effort, Failure, Model, ThinkingMode};

/// Os modelos listados que o catálogo descreve e que o Trama consegue usar, na ordem da listagem.
///
/// Fica de fora o modelo que o catálogo não descreve, que está obsoleto, que não chama tools, que
/// não escreve texto, que não informa a janela de contexto ou cujo pacote não é de uma API
/// conhecida; no Zen, também o modelo gratuito. Uma listagem com modelos que deviam servir e
/// nenhum que sirva é falha.
pub(super) fn models(body: &str, plan: Plan, listed: &[String]) -> Result<Vec<Model>, Failure> {
    let mut document: HashMap<String, Value> =
        serde_json::from_str(body).map_err(|error| unreadable(&error.to_string()))?;
    let key = plan.catalog_key();
    let provider = document
        .remove(key)
        .ok_or_else(|| unreadable(&format!("o provider `{key}` não está no catálogo")))?;
    let provider: Provider =
        serde_json::from_value(provider).map_err(|error| unreadable(&error.to_string()))?;
    let mut expected = listed.len();
    let mut models = Vec::new();
    for id in listed {
        let Some(entry) = provider.models.get(id) else {
            continue;
        };
        let Ok(entry) = Entry::deserialize(entry) else {
            continue;
        };
        if entry.is_deprecated() || (plan == Plan::Zen && entry.is_free()) {
            expected -= 1;
            continue;
        }
        if let Some(model) = entry.into_model(id, provider.npm.as_deref()) {
            models.push(model);
        }
    }
    if models.is_empty() && expected > 0 {
        return Err(Failure::new(
            FailureCategory::Internal,
            None,
            format!("o catálogo do {plan} não tem nenhum modelo que o Trama consiga usar"),
        ));
    }
    Ok(models)
}

/// O nível de esforço de um valor do catálogo, sem diferença de caixa nem espaços. `none` não é
/// um nível de esforço: é o thinking desligado.
fn effort(value: &str) -> Option<Effort> {
    match value.trim().to_ascii_lowercase().as_str() {
        "minimal" => Some(Effort::Minimal),
        "low" => Some(Effort::Low),
        "medium" => Some(Effort::Medium),
        "high" => Some(Effort::High),
        "xhigh" => Some(Effort::XHigh),
        "max" => Some(Effort::Max),
        _ => None,
    }
}

/// A API de um pacote do AI SDK.
fn api(npm: &str) -> Option<Api> {
    match npm {
        "@ai-sdk/anthropic" => Some(Api::Messages),
        "@ai-sdk/openai" => Some(Api::Responses),
        "@ai-sdk/openai-compatible" => Some(Api::ChatCompletions),
        "@ai-sdk/google" => Some(Api::Gemini),
        _ => None,
    }
}

fn unreadable(detail: &str) -> Failure {
    Failure::new(
        FailureCategory::Internal,
        None,
        format!("o catálogo de modelos do OpenCode está ilegível: {detail}"),
    )
}

/// Um provider do catálogo: o pacote padrão dos modelos dele e os modelos por id.
#[derive(Debug, Deserialize)]
struct Provider {
    #[serde(default)]
    npm: Option<String>,
    #[serde(default)]
    models: HashMap<String, Value>,
}

/// Um modelo do catálogo.
#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    reasoning: bool,
    #[serde(default)]
    reasoning_options: Vec<ReasoningOption>,
    #[serde(default)]
    tool_call: bool,
    #[serde(default)]
    modalities: Modalities,
    #[serde(default)]
    limit: Limits,
    #[serde(default)]
    cost: Option<Cost>,
    #[serde(default)]
    status: Option<String>,
    /// O pacote do modelo, quando não é o do provider.
    #[serde(default)]
    provider: Option<Package>,
}

/// Uma opção de raciocínio do modelo; os níveis de esforço vêm na de tipo `effort`.
#[derive(Debug, Deserialize)]
struct ReasoningOption {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    values: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Modalities {
    #[serde(default)]
    input: Vec<String>,
    #[serde(default)]
    output: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
struct Limits {
    #[serde(default)]
    context: Option<u64>,
    #[serde(default)]
    output: Option<u32>,
}

#[derive(Debug, Deserialize)]
struct Cost {
    #[serde(default)]
    input: f64,
    #[serde(default)]
    output: f64,
}

#[derive(Debug, Deserialize)]
struct Package {
    #[serde(default)]
    npm: Option<String>,
}

impl Entry {
    fn is_deprecated(&self) -> bool {
        self.status.as_deref() == Some("deprecated")
    }

    fn is_free(&self) -> bool {
        self.cost
            .as_ref()
            .is_some_and(|cost| cost.input == 0.0 && cost.output == 0.0)
    }

    /// O modelo do catálogo, ou `None` quando o Trama não consegue usá-lo.
    fn into_model(self, id: &str, provider_npm: Option<&str>) -> Option<Model> {
        let writes_text = self.modalities.output.iter().any(|kind| kind == "text");
        let context = self.limit.context.filter(|&context| context > 0);
        if self.id != id || !self.tool_call || !writes_text || context.is_none() {
            return None;
        }
        let npm = self
            .provider
            .and_then(|package| package.npm)
            .or_else(|| provider_npm.map(str::to_owned))?;
        let mut model = Model::new(id);
        model.display_name = self.name.unwrap_or_else(|| id.to_owned());
        model.context_window = context;
        model.max_output_tokens = self.limit.output;
        // A catalog that lists the input says whether the model reads images.
        model.images = self.modalities.input.is_empty()
            || self.modalities.input.iter().any(|kind| kind == "image");
        if self.reasoning {
            model.thinking = ThinkingMode::Adaptive;
            let mut efforts: Vec<Effort> = self
                .reasoning_options
                .iter()
                .filter(|option| option.kind == "effort")
                .flat_map(|option| option.values.iter().filter_map(|value| effort(value)))
                .collect();
            efforts.sort();
            efforts.dedup();
            model.efforts = efforts;
        }
        model.api = Some(api(&npm)?);
        Some(model)
    }
}
