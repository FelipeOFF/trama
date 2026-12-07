//! The composer's Vim mode (#154, L38).
//!
//! It is Zed's `vim` crate over Zed's editor, as in Zed's agent composer: the composer's editor
//! takes modal editing, and the instance's `vim_mode` setting turns Zed's Vim mode on with Zed's
//! Vim keymap. The file editor's tabs take it too (#204). A change of the setting in the file
//! reaches the open editors at once. The reference has no Vim mode; this is an addition of Trama.

use std::path::{Path, PathBuf};

use gpui::{App, AsyncApp, BorrowAppContext as _, Global, KeyBinding, KeyContext, Task};
use settings::{KeymapFile, SettingsStore, VIM_KEYMAP_PATH};
use trama_runtime::{Settings, SettingsScope};

use crate::file_tab;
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

/// The key of the setting: with `true`, the composer and the file tabs take the Vim keys and open
/// in normal mode.
pub const VIM_MODE_KEY: &str = "vim_mode";

/// Whether Vim mode is on, from the instance's settings file; a file that is missing or does not
/// hold valid settings gives the default, `false`.
pub fn vim_mode(file: &Path) -> bool {
    read(file).unwrap_or_else(|error| {
        tracing::warn!(%error, "the Vim mode setting could not be read; it stays off");
        false
    })
}

fn read(file: &Path) -> Result<bool, trama_runtime::SettingsError> {
    Settings::load([(SettingsScope::Instance, file)])
        .and_then(|settings| settings.get::<bool>(VIM_MODE_KEY))
        .map(|value| value.unwrap_or(false))
}

/// The watch over the instance's settings file, which applies a change of `vim_mode` at once.
struct SettingsWatch {
    file: PathBuf,
    _watcher: notify::RecommendedWatcher,
    _task: Task<()>,
}

impl Global for SettingsWatch {}

/// Follows the setting in the instance's settings file: each change of the file turns Vim mode
/// on or off in the open editors (#204). A file that does not hold valid settings, as one half
/// written, leaves the mode as it was.
pub(crate) fn follow(file: PathBuf, cx: &mut App) {
    if cx
        .try_global::<SettingsWatch>()
        .is_some_and(|watch| watch.file == file)
    {
        return;
    }
    let Some(folder) = file.parent().map(Path::to_path_buf) else {
        return;
    };
    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
    // The watcher reports the folder's real path, which a link in the path changes.
    let real = std::fs::canonicalize(&folder)
        .ok()
        .zip(file.file_name())
        .map(|(folder, name)| folder.join(name));
    let observed: Vec<PathBuf> = std::iter::once(file.clone()).chain(real).collect();
    let handler = move |event: notify::Result<notify::Event>| {
        if event.is_ok_and(|event| event.paths.iter().any(|path| observed.contains(path))) {
            sender.send(()).ok();
        }
    };
    let watcher = notify::recommended_watcher(handler).and_then(|mut watcher| {
        notify::Watcher::watch(&mut watcher, &folder, notify::RecursiveMode::NonRecursive)?;
        Ok(watcher)
    });
    let watcher = match watcher {
        Ok(watcher) => watcher,
        Err(error) => {
            tracing::warn!(%error, "the settings file is not watched; Vim mode changes on the next start");
            return;
        }
    };
    let read_file = file.clone();
    let task = cx.spawn(async move |cx: &mut AsyncApp| {
        while receiver.recv().await.is_some() {
            while receiver.try_recv().is_ok() {}
            let Ok(enabled) = read(&read_file) else {
                continue;
            };
            cx.update(|cx| {
                if let Err(error) = set_vim_mode(enabled, cx) {
                    tracing::warn!(%error, "the Vim mode could not be set");
                }
            });
        }
    });
    cx.set_global(SettingsWatch {
        file,
        _watcher: watcher,
        _task: task,
    });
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

/// The composer's search, on the keys of Zed's Vim search, and in a file tab the tab's search
/// and command line (#204), with `ZZ` and `ZQ`, which close the tab.
fn search_key_bindings() -> Vec<KeyBinding> {
    let context = Some(SEARCH_KEYS_CONTEXT);
    let file = format!(
        "{} > Editor && {SEARCH_KEYS_CONTEXT}",
        file_tab::FILE_EDITOR_CONTEXT
    );
    let file_normal = format!(
        "{} > Editor && vim_mode == normal",
        file_tab::FILE_EDITOR_CONTEXT
    );
    let file = Some(file.as_str());
    let file_normal = Some(file_normal.as_str());
    vec![
        KeyBinding::new("/", ComposerSearch, context),
        KeyBinding::new("?", ComposerSearchBackward, context),
        KeyBinding::new("n", ComposerNextMatch, context),
        KeyBinding::new("shift-n", ComposerPreviousMatch, context),
        KeyBinding::new("/", file_tab::FileVimSearch, file),
        KeyBinding::new("?", file_tab::FileVimSearchBackward, file),
        KeyBinding::new("n", file_tab::FileVimNextMatch, file),
        KeyBinding::new("shift-n", file_tab::FileVimPreviousMatch, file),
        KeyBinding::new(":", file_tab::FileVimCommand, file_normal),
        KeyBinding::new("shift-z shift-z", crate::CloseFile, file_normal),
        KeyBinding::new("shift-z shift-q", crate::CloseFile, file_normal),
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
