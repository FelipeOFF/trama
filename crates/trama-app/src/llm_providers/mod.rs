//! The page Settings › LLM Providers (#228, L146, L173), as the reference's
//! `llm_providers_settings_page`.
//!
//! Its sections, from the top: the built-in providers with their API keys ([`keys`]).
//!
//! The keys go to the instance's encrypted credentials through the runtime; everything else the
//! page changes goes to the instance's settings file, so the agent can read and change it too.
//! Each change tells the instance that the providers changed, and the model selector of every
//! open thread reads its catalog again at once.

pub mod keys;

use std::sync::Arc;

use gpui::{Context, Task, Window, px};
use tokio::sync::broadcast::error::RecvError;
use trama_runtime::InstanceEvent;
use ui::prelude::*;

use crate::Host;
use crate::settings_window::LLM_PROVIDERS;
use crate::style::{self, color};

pub use keys::{KEY_PROVIDERS, KeyRow};

/// The section of the built-in providers.
pub const PROVIDERS: &str = "Providers";

/// The page.
pub struct LlmProvidersPage {
    host: Arc<Host>,
    keys: Vec<KeyRow>,
    keys_loaded: bool,
    _events: Task<()>,
}

impl LlmProvidersPage {
    pub(crate) fn new(host: Arc<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keys = KEY_PROVIDERS
            .into_iter()
            .map(|provider| KeyRow::new(provider, window, cx))
            .collect();
        let events = Self::follow_instance(&host, cx);
        let page = Self {
            host,
            keys,
            keys_loaded: false,
            _events: events,
        };
        page.reload_keys(cx);
        page
    }

    /// Reads the page again when the providers or the agents change, here or anywhere else in
    /// this runtime.
    fn follow_instance(host: &Host, cx: &Context<Self>) -> Task<()> {
        let mut events = host.runtime().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let reload = match events.recv().await {
                    Ok(InstanceEvent::ProvidersChanged) | Err(RecvError::Lagged(_)) => true,
                    Ok(_) => false,
                    Err(RecvError::Closed) => break,
                };
                if reload && this.update(cx, |this, cx| this.reload_keys(cx)).is_err() {
                    break;
                }
            }
        })
    }

    /// The host of the page's runtime.
    pub const fn host(&self) -> &Arc<Host> {
        &self.host
    }

    /// The rows of the built-in providers.
    pub fn key_rows(&self) -> &[KeyRow] {
        &self.keys
    }

    /// Whether the keys were read once.
    pub const fn keys_loaded(&self) -> bool {
        self.keys_loaded
    }
}

impl std::fmt::Debug for LlmProvidersPage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LlmProvidersPage").finish_non_exhaustive()
    }
}

/// A section's header, as the reference's `SettingsSectionHeader`: monospaced and muted, over a
/// line.
pub(crate) fn section_header(title: &'static str) -> impl IntoElement {
    div()
        .w_full()
        .pb_1()
        .border_b_1()
        .border_color(color(style::BORDER_VARIANT))
        .font_family(".ZedMono")
        .text_size(px(13.))
        .text_color(color(style::TEXT_MUTED))
        .child(title)
}

pub(crate) fn muted(text: impl Into<SharedString>) -> impl IntoElement {
    Label::new(text).size(LabelSize::Small).color(Color::Muted)
}

impl Render for LlmProvidersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self
            .keys
            .iter()
            .map(|row| Self::render_key_row(row, cx).into_any_element())
            .collect::<Vec<_>>();
        v_flex()
            .id("settings-page-llm-providers")
            .debug_selector(|| "settings-page-llm-providers".to_owned())
            .key_context("LlmProvidersSettingsPage")
            .flex_1()
            .h_full()
            .overflow_y_scroll()
            .px_8()
            .pt_10()
            .pb_8()
            .gap_6()
            .child(Headline::new(LLM_PROVIDERS).size(HeadlineSize::Large))
            .child(
                v_flex()
                    .debug_selector(|| "llm-providers-section-providers".to_owned())
                    .child(section_header(PROVIDERS))
                    .children(rows),
            )
    }
}
