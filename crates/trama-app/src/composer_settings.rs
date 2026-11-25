//! The composer's settings.
//!
//! They live in the instance's settings file, so the agent can read and change them too: which
//! keys send the message (L39), how the images show and from what size a paste becomes an
//! attachment (L40).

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

/// The keys that send to a new fork while the modifier sends: ⌘⇧↩, or Ctrl+⇧+↩ off macOS. With ↩
/// sending, the modifier's keys send to the fork instead ([`send_keys`]).
pub const fn fork_keys() -> &'static str {
    if cfg!(target_os = "macos") {
        "cmd-shift-enter"
    } else {
        "ctrl-shift-enter"
    }
}

/// How the keys that send to a new fork read in the interface, for the mode of the send keys.
pub const fn fork_label(send_with_modifier: bool) -> &'static str {
    match (send_with_modifier, cfg!(target_os = "macos")) {
        (true, true) => "⌘⇧↩",
        (true, false) => "Ctrl+⇧+↩",
        (false, _) => modifier_label(),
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

/// The key of how the images of the transcript show (L40).
pub const IMAGE_DISPLAY_KEY: &str = "thread_layout.image_display";
/// The key of the size, in characters, from which a pasted text becomes an attachment (L40).
pub const PASTE_ATTACHMENT_KEY: &str = "composer.paste_attachment_chars";
/// The size from which a pasted text becomes an attachment when the setting is unset.
pub const DEFAULT_PASTE_ATTACHMENT_CHARS: usize = 2000;

/// How the images of the transcript show, under their "image ⌄" label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ImageDisplay {
    /// Folded: only the label shows, and unfolding shows the image at the column's width.
    Collapsed,
    /// A small preview under the label.
    Thumbnail,
    /// The image at the column's width, as in image 8.
    #[default]
    FullWidth,
}

/// How the images show, from the instance's settings file; a file that is missing or does not
/// hold valid settings gives the default, `full_width`.
pub fn image_display(file: &Path) -> ImageDisplay {
    match read(file, IMAGE_DISPLAY_KEY)
        .as_ref()
        .and_then(Value::as_str)
    {
        Some("collapsed") => ImageDisplay::Collapsed,
        Some("thumbnail") => ImageDisplay::Thumbnail,
        _ => ImageDisplay::FullWidth,
    }
}

/// The size, in characters, from which a pasted text becomes an attachment.
pub fn paste_attachment_chars(file: &Path) -> usize {
    read(file, PASTE_ATTACHMENT_KEY)
        .as_ref()
        .and_then(Value::as_u64)
        .and_then(|chars| usize::try_from(chars).ok())
        .unwrap_or(DEFAULT_PASTE_ATTACHMENT_CHARS)
}

fn read(file: &Path, key: &str) -> Option<Value> {
    let read = Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<Value>(key));
    match read {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(%error, key, "a composer setting could not be read; using its default");
            None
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
