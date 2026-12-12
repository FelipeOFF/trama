//! The Settings window (#228), as the reference's `SettingsWindow` of image 4: a window of its
//! own, with the navigation on the left and the page on the right.
//!
//! For now it has one page, LLM Providers (L173 brings it from the M6c); the other pages come
//! with the M6c, in the same window. ⌘, opens it, as the onboarding's "Set Up Later" and the
//! "No model is available" warning do; a window already open comes to the front. ⌘W and Escape
//! close it, as the reference's `SettingsWindow` bindings.

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Bounds, Context, Entity, FocusHandle, Focusable, Global, KeyBinding,
    TitlebarOptions, Window, WindowBounds, WindowHandle, WindowOptions, point, px, size,
};
use ui::prelude::*;

use crate::Host;
use crate::llm_providers::LlmProvidersPage;
use crate::style::{self, color};

/// The key context of the window, as the reference's.
pub const SETTINGS_WINDOW_CONTEXT: &str = "SettingsWindow";

/// The title of the page, in the navigation and over the page.
pub const LLM_PROVIDERS: &str = "LLM Providers";

const NAVIGATION_WIDTH: f32 = 240.;
/// The height of the strip at the top of the navigation, where the traffic lights are.
const TRAFFIC_LIGHTS_HEIGHT: f32 = 44.;

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's `actions!` derives `PartialEq` only"
)]
mod actions {
    gpui::actions!(
        settings_window,
        [
            /// Closes the Settings window.
            CloseWindow,
        ]
    );
}
pub use actions::CloseWindow;

/// The open Settings window, if there is one.
#[derive(Default)]
struct OpenSettingsWindow(Option<WindowHandle<SettingsWindow>>);

impl Global for OpenSettingsWindow {}

/// The keys of the window, as the reference's: ⌘W and Escape close it.
pub fn key_bindings() -> Vec<KeyBinding> {
    let close = if cfg!(target_os = "macos") {
        "cmd-w"
    } else {
        "ctrl-w"
    };
    vec![
        KeyBinding::new(close, CloseWindow, Some(SETTINGS_WINDOW_CONTEXT)),
        KeyBinding::new("escape", CloseWindow, Some(SETTINGS_WINDOW_CONTEXT)),
        // ↩ in a field of the page keeps what it holds.
        KeyBinding::new(
            "enter",
            menu::Confirm,
            Some("SettingsWindow > ProviderKeyField > Editor"),
        ),
    ]
}

/// The window open now, if one is.
pub fn current(cx: &App) -> Option<WindowHandle<SettingsWindow>> {
    cx.try_global::<OpenSettingsWindow>()
        .and_then(|open| open.0)
        .filter(|handle| {
            let handle: gpui::AnyWindowHandle = (*handle).into();
            cx.windows().contains(&handle)
        })
}

/// Opens Settings › LLM Providers, or brings the open window to the front.
pub fn open(host: &Arc<Host>, cx: &mut App) -> Option<WindowHandle<SettingsWindow>> {
    if let Some(handle) = current(cx) {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .ok()?;
        return Some(handle);
    }
    let bounds = Bounds::centered(None, size(px(920.), px(680.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some("Settings".into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(12.), px(11.))),
        }),
        ..WindowOptions::default()
    };
    let host = Arc::clone(host);
    let opened = cx.open_window(options, |window, cx| {
        theme_settings::setup_ui_font(window, cx);
        cx.new(|cx| SettingsWindow::new(host, window, cx))
    });
    match opened {
        Ok(handle) => {
            cx.set_global(OpenSettingsWindow(Some(handle)));
            Some(handle)
        }
        Err(error) => {
            tracing::warn!(%error, "the settings window could not open");
            None
        }
    }
}

/// The Settings window: the navigation and the LLM Providers page.
pub struct SettingsWindow {
    page: Entity<LlmProvidersPage>,
    focus: FocusHandle,
}

impl SettingsWindow {
    fn new(host: Arc<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let page = cx.new(|cx| LlmProvidersPage::new(host, window, cx));
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { page, focus }
    }

    /// The LLM Providers page.
    pub const fn page(&self) -> &Entity<LlmProvidersPage> {
        &self.page
    }

    fn render_navigation() -> impl IntoElement {
        v_flex()
            .w(px(NAVIGATION_WIDTH))
            .h_full()
            .flex_none()
            .border_r_1()
            .border_color(color(style::BORDER_VARIANT))
            .bg(color(style::SIDEBAR_BACKGROUND))
            .child(div().h(px(TRAFFIC_LIGHTS_HEIGHT)).flex_none())
            .child(
                v_flex().px_2().gap_0p5().child(
                    h_flex()
                        .id("settings-nav-llm-providers")
                        .debug_selector(|| "settings-nav-llm-providers".to_owned())
                        .px_2()
                        .py_1()
                        .gap_1()
                        .rounded_md()
                        .bg(color(style::ROW_SELECTED))
                        .child(
                            Icon::new(IconName::ChevronRight)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(Label::new(LLM_PROVIDERS)),
                ),
            )
    }
}

impl std::fmt::Debug for SettingsWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsWindow").finish_non_exhaustive()
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .id("settings-window")
            .debug_selector(|| "settings-window".to_owned())
            .key_context(SETTINGS_WINDOW_CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|_, _: &CloseWindow, window, _| window.remove_window()))
            .size_full()
            .font_family(style::PROSE_FONT)
            .text_color(color(style::TEXT))
            .bg(color(style::CONTENT_BACKGROUND))
            .child(Self::render_navigation())
            .child(self.page.clone())
    }
}
