//! The composer's settings, in the instance's settings file, so the agent can read and change them
//! too: which keys send the message (L39).

use std::path::Path;

use serde_json::Value;
use trama_runtime::{Settings, SettingsScope, edit_settings_file};

/// The key of the setting: with `true`, ⌘↩ sends and ↩ breaks the line; with `false`, ↩ sends.
pub const SEND_WITH_MODIFIER_KEY: &str = "send_message_with_modifier";

/// The keys that send with the modifier: ⌘↩, or Ctrl+↩ off macOS (L13).
pub const fn send_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-enter"
    } else {
        "ctrl-enter"
    }
}

/// How the send keys read in the interface.
pub const fn modifier_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "⌘↩"
    } else {
        "Ctrl+↩"
    }
}

/// Whether the modifier sends, from the instance's settings file; a file that is missing or does
/// not hold valid settings gives the default, `true`.
pub fn send_with_modifier(file: &Path) -> bool {
    let read = Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<bool>(SEND_WITH_MODIFIER_KEY));
    match read {
        Ok(value) => value.unwrap_or(true),
        Err(error) => {
            tracing::warn!(%error, "the composer settings could not be read; using the defaults");
            true
        }
    }
}

/// Keeps the choice in the instance's settings file.
pub fn set_send_with_modifier(file: &Path, value: bool) {
    if let Err(error) = edit_settings_file(file, |root| {
        root.insert(SEND_WITH_MODIFIER_KEY.to_owned(), Value::Bool(value));
    }) {
        tracing::warn!(%error, "the send keys could not be saved");
    }
}
