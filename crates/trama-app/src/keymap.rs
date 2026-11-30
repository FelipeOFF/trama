//! The person's shortcuts, in the instance's `keymap.json` (#180).
//!
//! The account menu's Keymap (⌘/) opens the file, and the app reads it when its window opens, as
//! Zed reads its own: a list of sections, each with an optional `context` and the `bindings` from
//! keys to action names, as `trama_app::ToggleSidebar`. Its bindings come after the app's own, so a
//! key it binds wins over the default one in the same context. A file that does not parse is left
//! out, with a warning in the log, and the default shortcuts stay.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use gpui::{App, Global, KeyBinding};
use settings::{KeymapFile, KeymapFileLoadResult};

/// The name of the file, beside the instance's settings.
pub const FILE_NAME: &str = "keymap.json";

/// The keymap file of the instance whose settings file is `settings`.
pub fn path(settings: &Path) -> PathBuf {
    settings.with_file_name(FILE_NAME)
}

/// The file the app reads the person's shortcuts from.
struct UserKeymap(PathBuf);

impl Global for UserKeymap {}

/// Reads the person's shortcuts from the file, now and each time the keys are bound again.
pub(crate) fn use_file(path: PathBuf, cx: &mut App) {
    cx.set_global(UserKeymap(path));
    crate::bind_keys(crate::vim_mode::enabled(cx), cx);
}

/// The bindings of the person's file; none without a file or when it does not parse.
pub(crate) fn bindings(cx: &App) -> Vec<KeyBinding> {
    let Some(UserKeymap(path)) = cx.try_global::<UserKeymap>() else {
        return Vec::new();
    };
    let content = match std::fs::read_to_string(path) {
        Ok(content) => content,
        Err(error) if error.kind() == ErrorKind::NotFound => return Vec::new(),
        Err(error) => {
            tracing::warn!(%error, path = %path.display(), "the keymap file could not be read");
            return Vec::new();
        }
    };
    match KeymapFile::load(&content, cx) {
        KeymapFileLoadResult::Success { key_bindings } => key_bindings,
        KeymapFileLoadResult::SomeFailedToLoad {
            key_bindings,
            error_message,
        } => {
            tracing::warn!(%error_message, path = %path.display(), "some shortcuts of the keymap file were left out");
            key_bindings
        }
        KeymapFileLoadResult::JsonParseFailure { error } => {
            tracing::warn!(%error, path = %path.display(), "the keymap file does not parse");
            Vec::new()
        }
    }
}
