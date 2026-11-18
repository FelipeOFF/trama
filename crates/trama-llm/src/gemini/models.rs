//! A listagem de modelos do Gemini.

use serde::Deserialize;

use crate::Model;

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
}

impl Listed {
    pub(super) fn into_model(self) -> Model {
        let id = self
            .name
            .strip_prefix("models/")
            .unwrap_or(&self.name)
            .to_owned();
        let mut model = Model::new(id);
        if let Some(display_name) = self.display_name {
            model.display_name = display_name;
        }
        model.context_window = self.input_token_limit;
        model.max_output_tokens = self.output_token_limit;
        model
    }
}
