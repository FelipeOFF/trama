//! The composer's settings.
//!
//! They live in the instance's settings file, so the agent can read and change them too: which
//! keys send the message (L39), how the images show and from what size a paste becomes an
//! attachment (L40), and whether the introduction of a fork was dismissed (#142).

use std::path::Path;

use serde::Deserialize;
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

/// The key of how the images of the transcript show (L40).
pub const IMAGE_DISPLAY_KEY: &str = "thread_layout.image_display";
/// The key of the size, in characters, from which a pasted text becomes an attachment (L40).
pub const PASTE_ATTACHMENT_KEY: &str = "composer.paste_attachment_chars";
/// The key of whether the person dismissed the introduction of a fork (#142), as the reference's
/// `subthread_introduction_acknowledged`.
pub const FORK_INTRODUCTION_KEY: &str = "thread_layout.fork_introduction_acknowledged";
/// The size from which a pasted text becomes an attachment when the setting is unset.
pub const DEFAULT_PASTE_ATTACHMENT_CHARS: usize = 2000;

/// How the images of the transcript show, under their "image ⌄" label.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageDisplay {
    /// Folded: only the label shows, and unfolding shows the image at the column's width.
    Collapsed,
    /// A small preview under the label.
    Thumbnail,
    /// The image at the column's width, as in image 8.
    #[default]
    FullWidth,
}

/// The settings of the composer and of the open thread, read from the settings file at once.
///
/// A file that is missing or does not hold valid settings gives the defaults, and so does a key
/// with a value of the wrong kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComposerSettings {
    /// Whether ⌘↩ (Ctrl+↩ off macOS) sends, by default; with `false`, ↩ sends.
    pub send_with_modifier: bool,
    pub image_display: ImageDisplay,
    pub paste_attachment_chars: usize,
    /// Whether the person dismissed the introduction of a fork, for good (#142).
    pub fork_introduction_acknowledged: bool,
}

impl Default for ComposerSettings {
    fn default() -> Self {
        Self {
            send_with_modifier: true,
            image_display: ImageDisplay::default(),
            paste_attachment_chars: DEFAULT_PASTE_ATTACHMENT_CHARS,
            fork_introduction_acknowledged: false,
        }
    }
}

impl ComposerSettings {
    /// Reads the settings from the instance's settings file, once.
    pub fn load(file: &Path) -> Self {
        let defaults = Self::default();
        let settings = match Settings::load([(SettingsScope::Instance, file)]) {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "the composer settings could not be read; using the defaults");
                return defaults;
            }
        };
        Self {
            send_with_modifier: value(&settings, SEND_WITH_MODIFIER_KEY)
                .unwrap_or(defaults.send_with_modifier),
            image_display: value(&settings, IMAGE_DISPLAY_KEY).unwrap_or_default(),
            paste_attachment_chars: value::<u64>(&settings, PASTE_ATTACHMENT_KEY)
                .and_then(|chars| usize::try_from(chars).ok())
                .unwrap_or(defaults.paste_attachment_chars),
            fork_introduction_acknowledged: value(&settings, FORK_INTRODUCTION_KEY)
                .unwrap_or(defaults.fork_introduction_acknowledged),
        }
    }
}

fn value<T: serde::de::DeserializeOwned>(settings: &Settings, key: &str) -> Option<T> {
    settings.get::<T>(key).unwrap_or_else(|error| {
        tracing::warn!(%error, key, "a composer setting could not be read; using its default");
        None
    })
}

/// Whether the modifier sends, from the instance's settings file.
pub fn send_with_modifier(file: &Path) -> bool {
    ComposerSettings::load(file).send_with_modifier
}

/// Keeps the choice in the instance's settings file.
pub fn set_send_with_modifier(file: &Path, value: bool) {
    if let Err(error) = edit_settings_file(file, |root| {
        root.insert(SEND_WITH_MODIFIER_KEY.to_owned(), Value::Bool(value));
    }) {
        tracing::warn!(%error, "the send keys could not be saved");
    }
}

/// Keeps whether the introduction of a fork was dismissed, as "Dismiss" and "Reset Fork
/// Introduction" do (#142).
pub fn set_fork_introduction_acknowledged(file: &Path, value: bool) {
    if let Err(error) = edit_settings_file(file, |root| {
        let layout = root
            .entry("thread_layout")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !layout.is_object() {
            *layout = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(layout) = layout {
            layout.insert(
                "fork_introduction_acknowledged".to_owned(),
                Value::Bool(value),
            );
        }
    }) {
        tracing::warn!(%error, "the fork introduction could not be saved");
    }
}

/// Keeps whether the compaction at the trigger is automatic, as the ring's "Automatic
/// Compaction" does (#168), in the runtime's `compaction.automatic`.
pub fn set_automatic_compaction(file: &Path, value: bool) {
    if let Err(error) = edit_settings_file(file, |root| {
        let compaction = root
            .entry("compaction")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !compaction.is_object() {
            *compaction = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(compaction) = compaction {
            compaction.insert("automatic".to_owned(), Value::Bool(value));
        }
    }) {
        tracing::warn!(%error, "the automatic compaction could not be saved");
    }
}
