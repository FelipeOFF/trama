//! The model picker's settings (#183), in the instance's settings file.
//!
//! As the reference's `model_picker`: the favorite models, which the picker stars and ⌥⇥ cycles,
//! and whether the sources pane is collapsed (`ToggleModelPickerSources`, ⌘B, which remembers the
//! layout). The agent can read and change them too.

use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use trama_runtime::{ModelSpec, Settings, SettingsScope, edit_settings_file};

/// The key of the favorite models.
pub const FAVORITES_KEY: &str = "model_picker.favorites";
/// The key of whether the sources pane is collapsed.
pub const SOURCES_COLLAPSED_KEY: &str = "model_picker.sources_collapsed";
/// The key of the "Additional Models" (#228).
pub const CUSTOM_MODELS_KEY: &str = "model_picker.custom_models";
/// The key of the models hidden from the picker (#228).
pub const HIDDEN_MODELS_KEY: &str = "model_picker.hidden_models";

/// A favorite model, as the reference keeps it: the provider's or agent's id and the model's.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Favorite {
    pub provider_id: String,
    pub model_id: String,
}

impl Favorite {
    pub fn of(spec: &ModelSpec) -> Self {
        Self {
            provider_id: spec.provider.clone(),
            model_id: spec.model.clone(),
        }
    }

    pub fn is(&self, spec: &ModelSpec) -> bool {
        self.provider_id == spec.provider && self.model_id == spec.model
    }

    pub fn spec(&self) -> ModelSpec {
        ModelSpec::new(&self.provider_id, &self.model_id)
    }
}

/// The picker's settings, read from the settings file at once.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModelPickerSettings {
    /// The favorite models, in the order the person starred them.
    pub favorites: Vec<Favorite>,
    pub sources_collapsed: bool,
    /// The "Additional Models" of Settings › LLM Providers (#228).
    pub custom_models: Vec<Favorite>,
    /// The models "Models Shown in Picker" hides (#228).
    pub hidden_models: Vec<Favorite>,
}

impl ModelPickerSettings {
    /// Reads the settings from the instance's settings file. A file that is missing or does not
    /// hold valid settings gives the defaults, with a warning in the log, and so does a key with a
    /// value of the wrong kind.
    pub fn load(file: &Path) -> Self {
        let settings = match Settings::load([(SettingsScope::Instance, file)]) {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "the model picker settings could not be read; using the defaults");
                return Self::default();
            }
        };
        Self {
            favorites: value(&settings, FAVORITES_KEY).unwrap_or_default(),
            sources_collapsed: value(&settings, SOURCES_COLLAPSED_KEY).unwrap_or_default(),
            custom_models: value(&settings, CUSTOM_MODELS_KEY).unwrap_or_default(),
            hidden_models: value(&settings, HIDDEN_MODELS_KEY).unwrap_or_default(),
        }
    }

    pub fn is_favorite(&self, spec: &ModelSpec) -> bool {
        self.favorites.iter().any(|favorite| favorite.is(spec))
    }
}

fn value<T: serde::de::DeserializeOwned>(settings: &Settings, key: &str) -> Option<T> {
    settings.get::<T>(key).unwrap_or_else(|error| {
        tracing::warn!(%error, key, "a model picker setting could not be read; using its default");
        None
    })
}

/// Stars the model, or takes its star away, in the instance's settings file; the other favorites
/// stay as they are.
pub fn toggle_favorite(file: &Path, spec: &ModelSpec) {
    let mut favorites = ModelPickerSettings::load(file).favorites;
    match favorites.iter().position(|favorite| favorite.is(spec)) {
        Some(at) => {
            favorites.remove(at);
        }
        None => favorites.push(Favorite::of(spec)),
    }
    let favorites = serde_json::to_value(favorites).unwrap_or_else(|_| Value::Array(Vec::new()));
    set(file, "favorites", favorites);
}

/// Keeps whether the sources pane is collapsed.
pub fn set_sources_collapsed(file: &Path, collapsed: bool) {
    set(file, "sources_collapsed", Value::Bool(collapsed));
}

fn set(file: &Path, key: &str, value: Value) {
    if let Err(error) = set_in(file, key, &value) {
        tracing::warn!(%error, key, "the model picker setting could not be saved");
    }
}

/// Sets `model_picker.<key>` in the settings file.
pub fn set_in(file: &Path, key: &str, value: &Value) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let picker = root
            .entry("model_picker")
            .or_insert_with(|| Value::Object(Map::new()));
        if !picker.is_object() {
            *picker = Value::Object(Map::new());
        }
        if let Value::Object(picker) = picker {
            picker.insert(key.to_owned(), value.clone());
        }
    })
    .map(drop)
}
