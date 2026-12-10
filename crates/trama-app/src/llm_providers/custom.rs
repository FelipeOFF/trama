//! The Custom Providers of the page (#228), as the reference's `CustomProviderForm`.
//!
//! "Add Provider" and its presets open the form in place of the page, as the reference's
//! subpage "Custom Provider": the provider's name, which is its id in `provider/model-id`, the
//! API URL, the API key, the API mode and the custom headers. "Save Provider" writes
//! `providers.<id>` to the instance's settings file, with the preset when the form keeps the
//! preset's address and API, and keeps the key in the encrypted credentials (`custom:<id>`).
//! "Edit Provider" opens the form again and "Remove Provider" removes the provider and its key,
//! without a confirmation, as the reference's.

use editor::Editor;
use gpui::{ClickEvent, Context, Entity, Window};
use serde_json::{Map, Value};
use trama_runtime::auth::ProviderId;
use trama_runtime::{
    CustomPreset, KNOWN_AGENTS, edit_settings_file, preset_from_setting, preset_provider_id,
    preset_setting,
};
use ui::{ContextMenu, DropdownMenu, prelude::*};

use super::{LlmProvidersPage, muted, section_header};

/// The reference's texts.
pub const CUSTOM_PROVIDERS: &str = "Custom Providers";
pub const ADD_PROVIDER: &str = "Add Provider";
pub const ADD_PROVIDER_DESCRIPTION: &str = "Connect providers like Mistral, DeepSeek, xAI, and Ollama using OpenAI Chat Completions, OpenAI Responses, or Anthropic Messages APIs.";
pub const EDIT_PROVIDER: &str = "Edit Provider";
pub const REMOVE_PROVIDER: &str = "Remove Provider";
pub const CUSTOM_PROVIDER: &str = "Custom Provider";
pub const PROVIDER_NAME: &str = "Provider name";
pub const PROVIDER_NAME_DESCRIPTION: &str = "Name the provider should be associated with.";
pub const ENTER_A_PROVIDER_NAME: &str = "Enter a provider name.";
pub const API_URL: &str = "API URL";
pub const API_URL_DESCRIPTION: &str = "The base URL of the provider.";
pub const ENTER_A_VALID_URL: &str = "Enter a valid HTTP or HTTPS base URL.";
pub const DUPLICATE_URL: &str = "A custom provider with this API URL already exists.";
pub const CREDENTIAL_HEADER: &str = "Use the API Key field to save credentials.";
pub const API_KEY: &str = "API Key";
pub const API_KEY_DESCRIPTION: &str = "Stored in the Trama's encrypted credentials.";
pub const KEEP_KEY: &str = "Leave blank to keep the current API key";
pub const API_MODE: &str = "API Mode";
pub const CUSTOM_HEADERS: &str = "Custom Headers";
pub const HEADER_NAME: &str = "Header Name";
pub const HEADER_VALUE: &str = "Header Value";
pub const ADD_HEADER: &str = "Add Header";
pub const REMOVE_HEADER: &str = "Remove Header";
pub const NO_HEADERS: &str = "No headers configured";
pub const CANCEL: &str = "Cancel";
pub const SAVE_PROVIDER: &str = "Save Provider";

/// The API a custom provider speaks, with the reference's names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiMode {
    ChatCompletions,
    Responses,
    Messages,
}

impl ApiMode {
    pub const ALL: [Self; 3] = [Self::ChatCompletions, Self::Responses, Self::Messages];

    pub const fn label(self) -> &'static str {
        match self {
            Self::ChatCompletions => "OpenAI Chat Completions",
            Self::Responses => "OpenAI Responses",
            Self::Messages => "Anthropic Messages",
        }
    }

    /// The value of `providers.<id>.api`.
    pub const fn setting(self) -> &'static str {
        match self {
            Self::ChatCompletions => "chat_completions",
            Self::Responses => "responses",
            Self::Messages => "messages",
        }
    }

    fn from_setting(value: &str) -> Self {
        Self::ALL
            .into_iter()
            .find(|mode| mode.setting() == value)
            .unwrap_or(Self::ChatCompletions)
    }
}

/// A custom provider of the settings, as the page lists it.
#[derive(Clone, PartialEq, Eq)]
pub struct CustomEntry {
    pub id: String,
    pub preset: Option<CustomPreset>,
    pub base_url: String,
    pub mode: ApiMode,
    pub headers: Vec<(String, String)>,
}

impl std::fmt::Debug for CustomEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CustomEntry")
            .field("id", &self.id)
            .field("preset", &self.preset)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

/// The custom providers of the instance's settings, in the order of their ids.
pub fn custom_entries(file: &std::path::Path) -> Vec<CustomEntry> {
    let values: Map<String, Value> = std::fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default();
    let Some(Value::Object(providers)) = values.get("providers") else {
        return Vec::new();
    };
    let mut entries: Vec<CustomEntry> = providers
        .iter()
        .filter(|(id, _)| !trama_runtime::is_builtin_provider(id))
        .filter_map(|(id, value)| {
            let section = value.as_object()?;
            let text = |key: &str| section.get(key).and_then(Value::as_str);
            let preset = text("preset").and_then(preset_from_setting);
            let base_url = text("base_url")
                .map(str::to_owned)
                .or_else(|| preset.map(|preset| preset.base_url().to_owned()))
                .unwrap_or_default();
            let mode = if preset.is_some() {
                ApiMode::ChatCompletions
            } else {
                ApiMode::from_setting(text("api").unwrap_or_default())
            };
            let headers = section
                .get("headers")
                .and_then(Value::as_object)
                .map(|headers| {
                    headers
                        .iter()
                        .filter_map(|(name, value)| {
                            Some((name.clone(), value.as_str()?.to_owned()))
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(CustomEntry {
                id: id.clone(),
                preset,
                base_url,
                mode,
                headers,
            })
        })
        .collect();
    entries.sort_by(|a, b| a.id.cmp(&b.id));
    entries
}

/// The form of a custom provider.
pub struct CustomForm {
    /// The provider being edited, whose id stays.
    pub editing: Option<String>,
    pub preset: Option<CustomPreset>,
    pub name: Entity<Editor>,
    pub url: Entity<Editor>,
    pub key: Entity<Editor>,
    pub mode: ApiMode,
    pub headers: Vec<(Entity<Editor>, Entity<Editor>)>,
    pub error: Option<SharedString>,
    pub saving: bool,
}

fn field(
    text: &str,
    placeholder: &str,
    masked: bool,
    window: &mut Window,
    cx: &mut Context<LlmProvidersPage>,
) -> Entity<Editor> {
    cx.new(|cx| {
        let mut editor = Editor::single_line(window, cx);
        editor.set_masked(masked, cx);
        editor.set_placeholder_text(placeholder, window, cx);
        editor.set_text(text, window, cx);
        editor
    })
}

impl std::fmt::Debug for CustomForm {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The fields may hold a key being typed: they stay out.
        f.debug_struct("CustomForm")
            .field("editing", &self.editing)
            .field("preset", &self.preset)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl CustomForm {
    fn new(
        entry: Option<&CustomEntry>,
        preset: Option<CustomPreset>,
        window: &mut Window,
        cx: &mut Context<LlmProvidersPage>,
    ) -> Self {
        let preset = entry.map_or(preset, |entry| entry.preset);
        let name = entry.map_or_else(
            || preset.map(preset_provider_id).unwrap_or_default(),
            |entry| entry.id.clone(),
        );
        let url = entry.map_or_else(
            || {
                preset
                    .map(CustomPreset::base_url)
                    .unwrap_or_default()
                    .to_owned()
            },
            |entry| entry.base_url.clone(),
        );
        let key_placeholder = if entry.is_some() { KEEP_KEY } else { "" };
        let headers = entry
            .map(|entry| entry.headers.clone())
            .unwrap_or_default()
            .into_iter()
            .map(|(header, value)| {
                (
                    field(&header, HEADER_NAME, false, window, cx),
                    field(&value, HEADER_VALUE, true, window, cx),
                )
            })
            .collect();
        Self {
            editing: entry.map(|entry| entry.id.clone()),
            preset,
            name: field(&name, ENTER_A_PROVIDER_NAME, false, window, cx),
            url: field(&url, "https://api.openai.com/v1", false, window, cx),
            key: field("", key_placeholder, true, window, cx),
            mode: entry.map_or(ApiMode::ChatCompletions, |entry| entry.mode),
            headers,
            error: None,
            saving: false,
        }
    }
}

/// What the form keeps, read from its fields.
struct Draft {
    id: String,
    url: String,
    key: String,
    mode: ApiMode,
    preset: Option<CustomPreset>,
    headers: Vec<(String, String)>,
}

impl Draft {
    /// Checks the draft against the providers that exist, with the reference's messages.
    fn check(&self, editing: Option<&str>, others: &[CustomEntry]) -> Result<(), &'static str> {
        if self.id.is_empty() {
            return Err(ENTER_A_PROVIDER_NAME);
        }
        if editing.is_none()
            && (!valid_id(&self.id)
                || trama_runtime::is_builtin_provider(&self.id)
                || others.iter().any(|other| other.id == self.id))
        {
            return Err(INVALID_NAME);
        }
        let valid_url = url::Url::parse(&self.url).is_ok_and(|url| {
            matches!(url.scheme(), "http" | "https")
                && url.host().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none()
        });
        if !valid_url {
            return Err(ENTER_A_VALID_URL);
        }
        let same = |url: &str| url.trim_end_matches('/') == self.url.trim_end_matches('/');
        if others
            .iter()
            .any(|other| Some(other.id.as_str()) != editing && same(&other.base_url))
        {
            return Err(DUPLICATE_URL);
        }
        if self.headers.iter().any(|(name, _)| credential_header(name)) {
            return Err(CREDENTIAL_HEADER);
        }
        Ok(())
    }

    /// The fields owned by the form in `providers.<id>`.
    fn section(&self) -> Map<String, Value> {
        let mut section = Map::new();
        match self.preset {
            Some(preset) if self.mode == ApiMode::ChatCompletions => {
                section.insert("preset".to_owned(), preset_setting(preset).into());
                if self.url.trim_end_matches('/') != preset.base_url().trim_end_matches('/') {
                    section.insert("base_url".to_owned(), self.url.clone().into());
                }
            }
            _ => {
                section.insert("api".to_owned(), self.mode.setting().into());
                section.insert("base_url".to_owned(), self.url.clone().into());
            }
        }
        if !self.headers.is_empty() {
            section.insert(
                "headers".to_owned(),
                Value::Object(
                    self.headers
                        .iter()
                        .map(|(name, value)| (name.clone(), Value::String(value.clone())))
                        .collect(),
                ),
            );
        }
        section
    }
}

fn credential_header(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "authorization"
            | "proxy-authorization"
            | "cookie"
            | "api-key"
            | "x-api-key"
            | "x-goog-api-key"
    )
}

/// A name that is not a provider's id: letters, digits, `-` and `_`.
pub const INVALID_NAME: &str =
    "Use letters, digits, - and _ in a name no other provider or agent has.";

fn valid_id(id: &str) -> bool {
    id.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        && !KNOWN_AGENTS.iter().any(|agent| agent.id == id)
}

/// Writes or removes `providers.<id>` in the instance's settings file.
fn write_provider(
    file: &std::path::Path,
    id: &str,
    section: Option<&Map<String, Value>>,
) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let providers = root
            .entry("providers")
            .or_insert_with(|| Value::Object(Map::new()));
        if !providers.is_object() {
            *providers = Value::Object(Map::new());
        }
        if let Value::Object(providers) = providers {
            match section {
                Some(section) => {
                    let mut values = providers
                        .remove(id)
                        .and_then(|value| value.as_object().cloned())
                        .unwrap_or_default();
                    for field in ["preset", "api", "base_url", "headers"] {
                        values.remove(field);
                    }
                    values.extend(section.clone());
                    providers.insert(id.to_owned(), Value::Object(values));
                }
                None => {
                    providers.remove(id);
                }
            }
        }
    })
    .map(drop)
}

impl LlmProvidersPage {
    pub(super) fn reload_custom(&mut self) {
        self.custom = custom_entries(&self.host.runtime().instance().settings());
    }

    /// Opens the form of a new provider, from the preset if one is given.
    pub fn open_custom_form(
        &mut self,
        preset: Option<CustomPreset>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.form = Some(CustomForm::new(None, preset, window, cx));
        cx.notify();
    }

    /// Opens the form of the provider `id` ("Edit Provider").
    pub fn edit_custom(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.custom_removals.contains(id) {
            return;
        }
        let Some(entry) = self.custom.iter().find(|entry| entry.id == id).cloned() else {
            return;
        };
        self.form = Some(CustomForm::new(Some(&entry), None, window, cx));
        cx.notify();
    }

    /// Closes the form without saving ("Cancel").
    pub fn close_custom_form(&mut self, cx: &mut Context<Self>) {
        self.form = None;
        cx.notify();
    }

    /// Picks the API of the provider in the form.
    pub fn set_custom_mode(&mut self, mode: ApiMode, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form {
            form.mode = mode;
            cx.notify();
        }
    }

    /// Adds an empty header to the form.
    pub fn add_custom_header(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let pair = (
            field("", HEADER_NAME, false, window, cx),
            field("", HEADER_VALUE, true, window, cx),
        );
        if let Some(form) = &mut self.form {
            form.headers.push(pair);
            cx.notify();
        }
    }

    /// Removes the form's header at `at`.
    pub fn remove_custom_header(&mut self, at: usize, cx: &mut Context<Self>) {
        if let Some(form) = &mut self.form
            && at < form.headers.len()
        {
            form.headers.remove(at);
            cx.notify();
        }
    }

    /// Saves the provider of the form ("Save Provider").
    pub fn save_custom(&mut self, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        if form.saving {
            return;
        }
        let text = |editor: &Entity<Editor>| editor.read(cx).text(cx).trim().to_owned();
        let draft = Draft {
            id: form.editing.clone().unwrap_or_else(|| text(&form.name)),
            url: text(&form.url),
            key: text(&form.key),
            mode: form.mode,
            preset: form.preset,
            headers: form
                .headers
                .iter()
                .map(|(name, value)| (text(name), text(value)))
                .filter(|(name, _)| !name.is_empty())
                .collect(),
        };
        if let Err(refused) = draft.check(form.editing.as_deref(), &self.custom) {
            form.error = Some(refused.into());
            cx.notify();
            return;
        }
        let file = self.host.runtime().instance().settings();
        if let Err(error) = write_provider(&file, &draft.id, Some(&draft.section())) {
            form.error = Some(error.into());
            cx.notify();
            return;
        }
        form.saving = true;
        form.error = None;
        cx.notify();
        let runtime = self.host.runtime().clone();
        let (id, key) = (draft.id, draft.key);
        let stored = self.host.spawn(async move {
            if !key.is_empty() {
                runtime
                    .set_provider_key(&ProviderId::Custom(id), &key)
                    .await?;
            }
            runtime.notify_providers_changed();
            Ok::<_, trama_runtime::RuntimeError>(())
        });
        cx.spawn(async move |this, cx| {
            let result = stored.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Ok(())) => this.form = None,
                    Ok(Err(error)) => {
                        if let Some(form) = &mut this.form {
                            form.saving = false;
                            form.error = Some(error.to_string().into());
                        }
                    }
                    Err(error) => {
                        if let Some(form) = &mut this.form {
                            form.saving = false;
                            form.error = Some(error.to_string().into());
                        }
                    }
                }
                this.reload_custom();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Removes the provider `id` and its key ("Remove Provider").
    pub fn remove_custom(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.custom_removals.insert(id.to_owned()) {
            return;
        }
        let file = self.host.runtime().instance().settings();
        let id = id.to_owned();
        let removed = self.host.spawn({
            let id = id.clone();
            let runtime = self.host.runtime().clone();
            async move {
                runtime
                    .logins()
                    .remove(&ProviderId::Custom(id.clone()))
                    .await
                    .map_err(|error| error.to_string())?;
                let saved = write_provider(&file, &id, None);
                runtime.notify_providers_changed();
                saved
            }
        });
        cx.spawn(async move |this, cx| {
            let result = removed
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result);
            this.update(cx, |this, cx| {
                this.custom_removals.remove(&id);
                this.settings_error = result.err().map(Into::into);
                this.reload_custom();
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

fn input(selector: String, editor: &Entity<Editor>) -> impl IntoElement {
    div()
        .debug_selector(move || selector)
        .w_full()
        .px_2()
        .py_1()
        .rounded_md()
        .border_1()
        .border_color(crate::style::color(crate::style::BORDER_VARIANT))
        .bg(crate::style::color(crate::style::ELEMENT_BACKGROUND))
        .child(editor.clone())
}

fn form_row(
    title: &'static str,
    description: Option<&'static str>,
    control: impl IntoElement,
) -> impl IntoElement {
    v_flex()
        .py_3()
        .gap_1()
        .child(Label::new(title))
        .when_some(description, |this, description| {
            this.child(muted(description))
        })
        .child(control)
}

fn small_button(
    selector: String,
    label: &'static str,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let id = selector.clone();
    div().self_start().debug_selector(move || selector).child(
        Button::new(SharedString::from(id), label)
            .style(ButtonStyle::Outlined)
            .on_click(on_click),
    )
}

impl LlmProvidersPage {
    /// The menus of the custom providers: "Add Provider" with its presets, and the API modes.
    pub(super) fn custom_menus(
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Entity<ContextMenu>, Entity<ContextMenu>) {
        let page = cx.entity().downgrade();
        let presets = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for preset in std::iter::once(None).chain(CustomPreset::ALL.map(Some)) {
                let page = page.clone();
                let label = preset.map_or("Custom", CustomPreset::name);
                menu = menu.entry(label, None, move |window, cx| {
                    page.update(cx, |page, cx| page.open_custom_form(preset, window, cx))
                        .ok();
                });
            }
            menu
        });
        let page = cx.entity().downgrade();
        let modes = ContextMenu::build(window, cx, move |mut menu, _, _| {
            for mode in ApiMode::ALL {
                let page = page.clone();
                menu = menu.entry(mode.label(), None, move |_, cx| {
                    page.update(cx, |page, cx| page.set_custom_mode(mode, cx))
                        .ok();
                });
            }
            menu
        });
        (presets, modes)
    }

    pub(super) fn render_custom(&self, cx: &Context<Self>) -> AnyElement {
        let menu = self.menus.0.clone();
        v_flex()
            .debug_selector(|| "llm-providers-section-custom".to_owned())
            .child(section_header(CUSTOM_PROVIDERS))
            .children(
                self.custom
                    .iter()
                    .map(|entry| self.render_custom_entry(entry, cx)),
            )
            .child(
                h_flex()
                    .py_3()
                    .gap_4()
                    .justify_between()
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .gap_0p5()
                            .child(Label::new(ADD_PROVIDER))
                            .child(muted(ADD_PROVIDER_DESCRIPTION)),
                    )
                    .child(
                        div()
                            .debug_selector(|| "add-custom-provider".to_owned())
                            .child(DropdownMenu::new("add-custom-provider", ADD_PROVIDER, menu)),
                    ),
            )
            .into_any_element()
    }

    fn render_custom_entry(&self, entry: &CustomEntry, cx: &Context<Self>) -> impl IntoElement {
        let id = entry.id.clone();
        let (edit, remove) = (id.clone(), id.clone());
        v_flex()
            .debug_selector({
                let id = id.clone();
                move || format!("custom-provider-{id}")
            })
            .py_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new(entry.id.clone()))
                    .child(muted(entry.base_url.clone()))
                    .child(div().flex_1())
                    .child(small_button(
                        format!("edit-custom-provider-{id}"),
                        EDIT_PROVIDER,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.edit_custom(&edit, window, cx);
                        }),
                    ))
                    .child(small_button(
                        format!("remove-custom-provider-{id}"),
                        REMOVE_PROVIDER,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.remove_custom(&remove, cx);
                        }),
                    )),
            )
            .child(self.render_preferences(&entry.id, &entry.id, cx))
    }

    /// The form, in place of the page, as the reference's subpage.
    fn render_headers(form: &CustomForm, cx: &Context<Self>) -> impl IntoElement {
        if form.headers.is_empty() {
            v_flex().child(muted(NO_HEADERS))
        } else {
            v_flex()
                .gap_2()
                .children(form.headers.iter().enumerate().map(|(at, (name, value))| {
                    h_flex()
                        .gap_2()
                        .child(
                            div()
                                .flex_1()
                                .child(input(format!("custom-header-name-{at}"), name)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .child(input(format!("custom-header-value-{at}"), value)),
                        )
                        .child(small_button(
                            format!("remove-custom-header-{at}"),
                            REMOVE_HEADER,
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                this.remove_custom_header(at, cx);
                            }),
                        ))
                }))
        }
    }

    pub(super) fn render_form(&self, form: &CustomForm, cx: &Context<Self>) -> AnyElement {
        let modes = self.menus.1.clone();
        let headers = Self::render_headers(form, cx);
        v_flex()
            .debug_selector(|| "custom-provider-form".to_owned())
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .debug_selector(|| "back-from-custom-provider".to_owned())
                            .child(
                                IconButton::new("back-from-custom-provider", IconName::ArrowLeft)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.close_custom_form(cx);
                                    })),
                            ),
                    )
                    .child(Headline::new(CUSTOM_PROVIDER).size(HeadlineSize::Large)),
            )
            .child(form_row(
                PROVIDER_NAME,
                Some(PROVIDER_NAME_DESCRIPTION),
                input("custom-provider-name".to_owned(), &form.name),
            ))
            .child(form_row(
                API_URL,
                Some(API_URL_DESCRIPTION),
                input("custom-provider-url".to_owned(), &form.url),
            ))
            .child(form_row(
                API_KEY,
                Some(API_KEY_DESCRIPTION),
                input("custom-provider-key".to_owned(), &form.key),
            ))
            .child(form_row(
                API_MODE,
                None,
                div()
                    .self_start()
                    .debug_selector(|| "custom-provider-mode".to_owned())
                    .child(DropdownMenu::new(
                        "custom-provider-mode",
                        form.mode.label(),
                        modes,
                    )),
            ))
            .child(form_row(
                CUSTOM_HEADERS,
                None,
                v_flex().gap_2().child(headers).child(small_button(
                    "add-custom-header".to_owned(),
                    ADD_HEADER,
                    cx.listener(|this, _: &ClickEvent, window, cx| {
                        this.add_custom_header(window, cx);
                    }),
                )),
            ))
            .when_some(form.error.clone(), |this, error| {
                this.child(
                    div()
                        .debug_selector(|| "custom-provider-error".to_owned())
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .child(
                h_flex()
                    .pt_3()
                    .gap_2()
                    .justify_end()
                    .child(small_button(
                        "cancel-custom-provider".to_owned(),
                        CANCEL,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.close_custom_form(cx)),
                    ))
                    .child(small_button(
                        "save-custom-provider".to_owned(),
                        SAVE_PROVIDER,
                        cx.listener(|this, _: &ClickEvent, _, cx| this.save_custom(cx)),
                    )),
            )
            .into_any_element()
    }
}
