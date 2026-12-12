//! The fields of their own that some built-in providers have on the page (#228).
//!
//! As the reference's: the `OpenRouter`'s "Allowed Providers" and "Provider Order", and the
//! GitHub Copilot's "GitHub Enterprise URL".
//!
//! Each one is a key of `providers.<id>` in the instance's settings file.

use std::path::Path;

use editor::Editor;
use gpui::{ClickEvent, Context, Entity, Window};
use serde_json::{Map, Value};
use trama_runtime::edit_settings_file;
use ui::{ContextMenu, DropdownMenu, prelude::*};

use super::{LlmProvidersPage, muted};

/// The reference's texts.
pub const ALLOWED_PROVIDERS: &str = "Allowed Providers";
pub const ALLOWED_PROVIDERS_DESCRIPTION: &str = "Comma-separated slugs of the OpenRouter providers that can serve requests from Trama. Leave blank to use your OpenRouter account defaults.";
pub const ALLOWED_PROVIDERS_PLACEHOLDER: &str = "e.g. deepinfra, fireworks";
pub const PROVIDER_ORDER: &str = "Provider Order";
pub const PROVIDER_ORDER_DESCRIPTION: &str =
    "How OpenRouter prioritizes the providers that can serve a request.";
pub const DEFAULT_ORDER: &str = "Default";
pub const HIGHEST_THROUGHPUT: &str = "Highest throughput";
pub const GITHUB_ENTERPRISE_URL: &str = "GitHub Enterprise URL";
pub const GITHUB_ENTERPRISE_DESCRIPTION: &str = "Leave blank for github.com.";
pub const SAVE: &str = "Save";

/// The fields, created once with the page.
pub struct ProviderFields {
    pub allowed: Entity<Editor>,
    pub github: Entity<Editor>,
    pub order_menu: Entity<ContextMenu>,
}

impl std::fmt::Debug for ProviderFields {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProviderFields").finish_non_exhaustive()
    }
}

fn single_line(
    placeholder: &str,
    window: &mut Window,
    cx: &mut Context<LlmProvidersPage>,
) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::single_line(window, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor
    })
}

/// What `providers.<id>` holds as text at `key`, or as a list joined with ", ".
fn current(file: &Path, id: &str, key: &str) -> String {
    let values: Map<String, Value> = std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    match values
        .get("providers")
        .and_then(|providers| providers.get(id))
        .and_then(|p| p.get(key))
    {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(", "),
        _ => String::new(),
    }
}

/// Sets `providers.<id>.<key>`, or removes it with `None`.
fn write(file: &Path, id: &str, key: &str, value: Option<Value>) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let providers = root
            .entry("providers")
            .or_insert_with(|| Value::Object(Map::new()));
        if !providers.is_object() {
            *providers = Value::Object(Map::new());
        }
        let Value::Object(providers) = providers else {
            return;
        };
        let section = providers
            .entry(id.to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if !section.is_object() {
            *section = Value::Object(Map::new());
        }
        if let Value::Object(section) = section {
            match &value {
                Some(value) => {
                    section.insert(key.to_owned(), value.clone());
                }
                None => {
                    section.remove(key);
                }
            }
            if section.is_empty() {
                providers.remove(id);
            }
        }
    })
    .map(drop)
}

impl ProviderFields {
    pub(super) fn new(
        file: &Path,
        window: &mut Window,
        cx: &mut Context<LlmProvidersPage>,
    ) -> Self {
        let allowed = single_line(ALLOWED_PROVIDERS_PLACEHOLDER, window, cx);
        let github = single_line("https://github.com", window, cx);
        let allowed_text = current(file, "openrouter", "allowed_providers");
        let github_text = current(file, "copilot", "github_url");
        allowed.update(cx, |editor, cx| editor.set_text(allowed_text, window, cx));
        github.update(cx, |editor, cx| editor.set_text(github_text, window, cx));
        let page = cx.entity().downgrade();
        let order_menu = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for (label, value) in [
                (DEFAULT_ORDER, None),
                (HIGHEST_THROUGHPUT, Some("throughput")),
            ] {
                let page = page.clone();
                menu = menu.entry(label, None, move |_, cx| {
                    page.update(cx, |page, cx| page.set_provider_order(value, cx))
                        .ok();
                });
            }
            menu
        });
        Self {
            allowed,
            github,
            order_menu,
        }
    }
}

impl LlmProvidersPage {
    fn write_provider_field(
        &mut self,
        id: &str,
        key: &str,
        value: Option<Value>,
        cx: &mut Context<Self>,
    ) {
        let file = self.host.runtime().instance().settings();
        match write(&file, id, key, value) {
            Ok(()) => {
                self.settings_error = None;
                self.host.runtime().notify_providers_changed();
            }
            Err(error) => self.settings_error = Some(error.into()),
        }
        cx.notify();
    }

    /// Keeps the `OpenRouter`'s allowed providers, from the comma-separated field.
    pub fn save_allowed_providers(&mut self, cx: &mut Context<Self>) {
        let text = self.fields.allowed.read(cx).text(cx);
        let slugs: Vec<Value> = text
            .split(',')
            .map(str::trim)
            .filter(|slug| !slug.is_empty())
            .map(|slug| Value::String(slug.to_owned()))
            .collect();
        let value = (!slugs.is_empty()).then(|| Value::Array(slugs));
        self.write_provider_field("openrouter", "allowed_providers", value, cx);
    }

    /// Keeps how the `OpenRouter` orders its providers: `None` for its default.
    pub fn set_provider_order(&mut self, order: Option<&str>, cx: &mut Context<Self>) {
        let value = order.map(|order| Value::String(order.to_owned()));
        self.write_provider_field("openrouter", "provider_order", value, cx);
    }

    /// Keeps the GitHub Enterprise URL of the Copilot, or github.com when blank.
    pub fn save_github_url(&mut self, cx: &mut Context<Self>) {
        let text = self.fields.github.read(cx).text(cx).trim().to_owned();
        let value = (!text.is_empty()).then_some(Value::String(text));
        self.write_provider_field("copilot", "github_url", value, cx);
    }

    fn provider_order(&self) -> &'static str {
        let file = self.host.runtime().instance().settings();
        if current(&file, "openrouter", "provider_order") == "throughput" {
            HIGHEST_THROUGHPUT
        } else {
            DEFAULT_ORDER
        }
    }

    pub(super) fn render_openrouter_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .gap_3()
            .child(field_row(
                ALLOWED_PROVIDERS,
                ALLOWED_PROVIDERS_DESCRIPTION,
                "openrouter-allowed-providers",
                &self.fields.allowed,
                cx.listener(|this, _: &ClickEvent, _, cx| this.save_allowed_providers(cx)),
                cx.listener(|this, _: &menu::Confirm, _, cx| this.save_allowed_providers(cx)),
            ))
            .child(
                h_flex()
                    .gap_4()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(Label::new(PROVIDER_ORDER))
                            .child(muted(PROVIDER_ORDER_DESCRIPTION)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "openrouter-provider-sort".to_owned())
                            .child(DropdownMenu::new(
                                "openrouter-provider-sort",
                                self.provider_order(),
                                self.fields.order_menu.clone(),
                            )),
                    ),
            )
    }

    pub(super) fn render_copilot_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        field_row(
            GITHUB_ENTERPRISE_URL,
            GITHUB_ENTERPRISE_DESCRIPTION,
            "copilot-github-url",
            &self.fields.github,
            cx.listener(|this, _: &ClickEvent, _, cx| this.save_github_url(cx)),
            cx.listener(|this, _: &menu::Confirm, _, cx| this.save_github_url(cx)),
        )
    }
}

fn field_row(
    title: &'static str,
    description: &'static str,
    selector: &'static str,
    editor: &Entity<Editor>,
    on_save: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    on_confirm: impl Fn(&menu::Confirm, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    v_flex()
        .gap_1()
        .child(Label::new(title))
        .child(muted(description))
        .child(
            h_flex()
                .gap_2()
                .child(
                    div()
                        .key_context(super::keys::KEY_FIELD_CONTEXT)
                        .debug_selector(move || format!("{selector}-field"))
                        .on_action(on_confirm)
                        .flex_1()
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(crate::style::color(crate::style::BORDER_VARIANT))
                        .bg(crate::style::color(crate::style::ELEMENT_BACKGROUND))
                        .child(editor.clone()),
                )
                .child(
                    div()
                        .debug_selector(move || format!("{selector}-save"))
                        .child(
                            Button::new(SharedString::from(format!("{selector}-save")), SAVE)
                                .style(ButtonStyle::Outlined)
                                .on_click(on_save),
                        ),
                ),
        )
}
