//! A listagem de modelos do Gemini e o que a referência aproveita dela.

use serde::Deserialize;

use crate::{Effort, Model, ThinkingMode};

/// Uma página da listagem.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Page {
    #[serde(default)]
    pub(super) models: Vec<Listed>,
    #[serde(default)]
    pub(super) next_page_token: Option<String>,
}

/// Um modelo como a listagem o descreve.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Listed {
    /// `models/{id}`.
    name: String,
    #[serde(default)]
    display_name: Option<String>,
    #[serde(default)]
    input_token_limit: Option<u64>,
    #[serde(default)]
    output_token_limit: Option<u32>,
    #[serde(default)]
    supported_generation_methods: Vec<String>,
    /// Se o modelo pensa.
    #[serde(default)]
    thinking: bool,
}

/// Os trechos do id que tiram o modelo do catálogo: voz, tempo real, imagem e os de uso
/// específico, que não respondem a um turno de agente.
const EXCLUDED: &[&str] = &[
    "tts",
    "live",
    "omni",
    "image",
    "audio",
    "latest",
    "banana",
    "computer",
    "robotics",
    "research",
    "embedding",
    "transcribe",
    "customtools",
];

/// Os níveis de pensamento da referência, do menor ao maior.
const LEVELS: [Effort; 4] = [Effort::Minimal, Effort::Low, Effort::Medium, Effort::High];

impl Listed {
    /// O modelo do catálogo, ou `None` quando a referência o deixa de fora: fora de
    /// `models/gemini-<versão>-…`, sem `generateContent`, com um trecho de [`EXCLUDED`] ou sem os
    /// dois limites de tokens.
    pub(super) fn into_model(self) -> Option<Model> {
        let id = self.name.strip_prefix("models/")?;
        let generates = self
            .supported_generation_methods
            .iter()
            .any(|method| method == "generateContent");
        let input = self.input_token_limit.filter(|limit| *limit > 0)?;
        let output = self.output_token_limit.filter(|limit| *limit > 0)?;
        if !generates || !is_chat_model(id) {
            return None;
        }
        let mut model = Model::new(id);
        if let Some(display_name) = self.display_name {
            model.display_name = display_name;
        }
        model.context_window = Some(input);
        model.max_output_tokens = Some(output);
        if self.thinking {
            model.thinking = ThinkingMode::Adaptive;
            model.efforts = levels(id);
        }
        Some(model)
    }
}

/// Se o id é `gemini-<versão>-…`, com a versão só de dígitos e pontos, e sem trecho excluído.
fn is_chat_model(id: &str) -> bool {
    let Some(rest) = id.strip_prefix("gemini-") else {
        return false;
    };
    let Some((version, _)) = rest.split_once('-') else {
        return false;
    };
    let numbered = !version.is_empty() && version.chars().all(|c| c.is_ascii_digit() || c == '.');
    numbered && !id.split('-').any(|segment| EXCLUDED.contains(&segment))
}

/// Os modelos que pensam só pelo orçamento, sem nível.
pub const BUDGET_ONLY: [&str; 3] = [
    "gemini-2.5-pro",
    "gemini-2.5-flash",
    "gemini-2.5-flash-lite",
];

/// Os modelos cujo menor nível é o `minimal`.
pub const FROM_MINIMAL: [&str; 4] = [
    "gemini-3.5-flash",
    "gemini-3.6-flash",
    "gemini-3.5-flash-lite",
    "gemini-3-flash-preview",
];

/// Os níveis que o modelo aceita, do menor que ele tem até `High`, como na referência. Os 2.5
/// pensam pelo orçamento, sem nível.
fn levels(id: &str) -> Vec<Effort> {
    if BUDGET_ONLY.contains(&id) {
        return Vec::new();
    }
    let lowest = if FROM_MINIMAL.contains(&id) {
        Effort::Minimal
    } else {
        Effort::Low
    };
    LEVELS
        .into_iter()
        .filter(|level| *level >= lowest)
        .collect()
}
