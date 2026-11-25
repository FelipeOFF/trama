//! The Trama desktop app, on GPUI and the Zed UI crates (L01). For now it holds the editor
//! spike (#135): the end of a thread with the composer in use, from fixed data.

pub mod fixture;
pub mod markdown;
pub mod style;
pub mod thread_view;

use gpui::{
    App, AppContext as _, AssetSource as _, BorrowAppContext as _, Bounds, KeyBinding,
    TitlebarOptions, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use settings::SettingsStore;

pub use thread_view::ThreadView;

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod app_actions {
    gpui::actions!(trama_app, [Quit]);
}
pub use app_actions::Quit;

/// Any error of the app's start-up.
pub type Error = Box<dyn std::error::Error + Send + Sync>;

/// Sets up the Zed crates the app uses: settings, theme, fonts, the editor and key bindings.
pub fn init(cx: &mut App) -> Result<(), Error> {
    settings::init(cx);
    // Before the theme starts, so the first theme already carries the overrides.
    let parsed = cx.update_global(|store: &mut SettingsStore, cx| {
        store.set_user_settings(style::SETTINGS, cx)
    });
    parsed.result()?;
    theme_settings::init(theme::LoadThemes::JustBase, cx);
    release_channel::init(semver::Version::new(0, 1, 0), cx);
    editor::init(cx);
    load_fonts(cx)?;
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.bind_keys(key_bindings());
    Ok(())
}

/// Loads the embedded fonts from the assets directly, so it works without the app's asset
/// source too, as in the GPUI test context.
fn load_fonts(cx: &App) -> Result<(), Error> {
    let mut fonts = Vec::new();
    for path in assets::Assets.list("fonts")? {
        if path.ends_with(".ttf")
            && let Some(font) = assets::Assets.load(&path)?
        {
            fonts.push(font);
        }
    }
    cx.text_system().add_fonts(fonts)?;
    Ok(())
}

fn key_bindings() -> Vec<KeyBinding> {
    use editor::actions::{
        Backspace, Copy, Cut, Delete, MoveLeft, MoveRight, Newline, Paste, Redo, SelectAll,
        SelectLeft, SelectRight, Undo,
    };
    use zed_actions::editor::{MoveDown, MoveUp};
    let editor = Some("Editor");
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("enter", Newline, editor),
        KeyBinding::new("backspace", Backspace, editor),
        KeyBinding::new("delete", Delete, editor),
        KeyBinding::new("left", MoveLeft, editor),
        KeyBinding::new("right", MoveRight, editor),
        KeyBinding::new("up", MoveUp, editor),
        KeyBinding::new("down", MoveDown, editor),
        KeyBinding::new("shift-left", SelectLeft, editor),
        KeyBinding::new("shift-right", SelectRight, editor),
        KeyBinding::new("cmd-a", SelectAll, editor),
        KeyBinding::new("cmd-z", Undo, editor),
        KeyBinding::new("cmd-shift-z", Redo, editor),
        KeyBinding::new("cmd-c", Copy, editor),
        KeyBinding::new("cmd-x", Cut, editor),
        KeyBinding::new("cmd-v", Paste, editor),
    ]
}

/// Opens the main window with the thread view.
pub fn open_window(cx: &mut App) -> Result<WindowHandle<ThreadView>, Error> {
    let bounds = Bounds::centered(None, size(px(1180.), px(860.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(fixture::THREAD_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(10.))),
        }),
        ..WindowOptions::default()
    };
    let window = cx.open_window(options, |window, cx| {
        theme_settings::setup_ui_font(window, cx);
        cx.new(|cx| ThreadView::new(window, cx))
    })?;
    Ok(window)
}
