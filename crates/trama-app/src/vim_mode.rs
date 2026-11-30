//! The composer's Vim mode (#154, L38).
//!
//! It is Zed's `vim` crate over Zed's editor, as in Zed's agent composer: the composer's editor
//! takes modal editing, and the instance's `vim_mode` setting turns Zed's Vim mode on with Zed's
//! Vim keymap. The reference has no Vim mode; this is an addition of Trama.

use std::path::Path;

use gpui::{App, BorrowAppContext as _, Global, KeyBinding, KeyContext};
use settings::{KeymapFile, SettingsStore, VIM_KEYMAP_PATH};
use trama_runtime::{Settings, SettingsScope};

use crate::{
    ComposerNextMatch, ComposerPreviousMatch, ComposerSearch, ComposerSearchBackward, Error,
};

/// Zed's Vim actions that search through a workspace's search bar, which the app has not: the
/// composer's own search takes their keys (#160).
const SEARCH_ACTIONS: [&str; 3] = [
    "vim::Search",
    "vim::MoveToNextMatch",
    "vim::MoveToPreviousMatch",
];

/// Where Zed's Vim keymap binds its search keys.
const SEARCH_KEYS_CONTEXT: &str = "VimControl && !menu";

/// The key of the setting: with `true`, the composer takes the Vim keys and opens in normal mode.
pub const VIM_MODE_KEY: &str = "vim_mode";

/// Whether Vim mode is on, from the instance's settings file; a file that is missing or does not
/// hold valid settings gives the default, `false`.
pub fn vim_mode(file: &Path) -> bool {
    let read = Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<bool>(VIM_MODE_KEY));
    match read {
        Ok(value) => value.unwrap_or(false),
        Err(error) => {
            tracing::warn!(%error, "the Vim mode setting could not be read; it stays off");
            false
        }
    }
}

/// Whether the app runs with Vim mode on.
struct VimMode(bool);

impl Global for VimMode {}

pub(crate) fn enabled(cx: &App) -> bool {
    cx.try_global::<VimMode>().is_some_and(|mode| mode.0)
}

/// Sets up Zed's Vim, off.
pub(crate) fn init(cx: &mut App) {
    command_palette_hooks::init(cx);
    vim::init(cx);
    cx.set_global(VimMode(false));
}

/// Turns Vim mode on or off in the app: the Zed setting that Vim follows, and the keymap, with
/// Zed's Vim keys between the editing keys and the app's own.
pub fn set_vim_mode(enabled: bool, cx: &mut App) -> Result<(), Error> {
    if cx
        .try_global::<VimMode>()
        .is_some_and(|mode| mode.0 == enabled)
    {
        return Ok(());
    }
    let user_settings = user_settings(enabled)?;
    let parsed = cx
        .update_global(|store: &mut SettingsStore, cx| store.set_user_settings(&user_settings, cx));
    parsed.result()?;
    cx.set_global(VimMode(enabled));
    crate::bind_keys(enabled, cx);
    Ok(())
}

/// The Zed crates' user settings: the app's look, with Vim mode on or off.
fn user_settings(enabled: bool) -> Result<String, Error> {
    let mut settings: serde_json::Map<String, serde_json::Value> =
        serde_json::from_str(crate::style::SETTINGS)?;
    settings.insert(VIM_MODE_KEY.to_owned(), enabled.into());
    Ok(serde_json::to_string(&settings)?)
}

/// Zed's Vim keymap, for the editors: the bindings of Vim's and the editor's actions and the keys
/// it unbinds. The bindings of Zed's panes, panels and palette are left out, since the app has
/// none of them.
pub(crate) fn key_bindings(cx: &App) -> Vec<KeyBinding> {
    let mut bindings = zed_key_bindings(cx);
    bindings.extend(search_key_bindings());
    bindings
}

/// The composer's search, on the keys of Zed's Vim search.
fn search_key_bindings() -> [KeyBinding; 4] {
    let context = Some(SEARCH_KEYS_CONTEXT);
    [
        KeyBinding::new("/", ComposerSearch, context),
        KeyBinding::new("?", ComposerSearchBackward, context),
        KeyBinding::new("n", ComposerNextMatch, context),
        KeyBinding::new("shift-n", ComposerPreviousMatch, context),
    ]
}

fn zed_key_bindings(cx: &App) -> Vec<KeyBinding> {
    let outside_editor = [KeyContext::new_with_defaults(cx.platform_info().os)];
    match KeymapFile::load_asset_allow_partial_failure(VIM_KEYMAP_PATH, cx) {
        Ok(bindings) => bindings
            .into_iter()
            // Pane shortcuts also match outside an editor, including some vim:: actions.
            .filter(|binding| {
                binding
                    .predicate()
                    .is_some_and(|context| !context.eval(&outside_editor))
            })
            .filter(|binding| for_editors(binding.action()))
            .collect(),
        Err(error) => {
            tracing::warn!(%error, "the Vim keymap could not be loaded");
            Vec::new()
        }
    }
}

fn for_editors(action: &dyn gpui::Action) -> bool {
    let name = action.name();
    if SEARCH_ACTIONS.contains(&name) {
        return false;
    }
    gpui::is_no_action(action) || name.starts_with("vim::") || name.starts_with("editor::")
}
