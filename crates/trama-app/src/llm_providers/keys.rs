//! The built-in providers of the page, each with its API key (#228).
//!
//! As the reference's `ConfigurableProvider` rows: the field "Enter an API key.", "API Key
//! Configured" with "Reset Key", "Paste API key from environment variable" and "Import Existing
//! Key".
//!
//! The key goes to the instance's encrypted credentials through the runtime, never to the
//! settings files nor to the log; the field is masked, and is cleared once the key is kept.

use editor::{Editor, EditorEvent};
use gpui::{ClickEvent, Context, Entity, Focusable as _, Subscription, Window};
use trama_runtime::ProviderKey;
use trama_runtime::auth::{Found, ProviderId};
use ui::prelude::*;

use super::{LlmProvidersPage, muted};

/// The reference's texts of a provider's key.
pub const ENTER_AN_API_KEY: &str = "Enter an API key.";
pub const API_KEY_CONFIGURED: &str = "API Key Configured";
pub const RESET_KEY: &str = "Reset Key";
pub const RESETTING: &str = "Resetting…";
pub const PASTE_FROM_ENVIRONMENT: &str = "Paste API key from environment variable";
pub const NO_EXISTING_OPENCODE_KEY: &str = "No existing OpenCode key was found.";

/// The error when the provider's variable has no value, as the reference's.
pub fn no_environment_variable(variable: &str) -> String {
    format!("No {variable} environment variable was found.")
}
pub const IMPORT_EXISTING_KEY: &str = "Import Existing Key";
pub const IMPORT_DESCRIPTION: &str =
    "Use a key from your existing OpenCode login on this computer.";
pub const SAVE_KEY: &str = "Save";
pub const API_KEY: &str = "API Key";

/// The key context of a key's field, where ↩ keeps the key.
pub const KEY_FIELD_CONTEXT: &str = "ProviderKeyField";

/// A built-in provider whose key the page takes, with the name the reference shows.
#[derive(Debug, Clone, Copy)]
pub struct KeyProvider {
    /// The id in `provider/model-id` and in the debug selectors.
    pub id: &'static str,
    pub name: &'static str,
    credential: fn() -> ProviderId,
}

impl KeyProvider {
    pub fn credential(&self) -> ProviderId {
        (self.credential)()
    }

    /// The xAI key configures the native Grok source, apart from the custom xAI preset (L181).
    pub fn catalog_id(&self) -> &'static str {
        if self.id == "xai" { "grok" } else { self.id }
    }
}

/// The built-in providers that take an API key, in the order of the reference's sources.
///
/// The subscriptions (`ChatGPT`, Grok, Copilot) sign in with the account instead; the xAI key is the
/// Grok source's when there is no login (L181).
pub const KEY_PROVIDERS: [KeyProvider; 7] = [
    KeyProvider {
        id: "anthropic",
        name: "Anthropic",
        credential: || ProviderId::Anthropic,
    },
    KeyProvider {
        id: "openai",
        name: "OpenAI",
        credential: || ProviderId::OpenAi,
    },
    KeyProvider {
        id: "google",
        name: "Google AI",
        credential: || ProviderId::Google,
    },
    KeyProvider {
        id: "openrouter",
        name: "OpenRouter",
        credential: || ProviderId::OpenRouter,
    },
    KeyProvider {
        id: "opencode",
        name: "OpenCode Zen",
        credential: || ProviderId::OpenCodeZen,
    },
    KeyProvider {
        id: "opencode-go",
        name: "OpenCode Go",
        credential: || ProviderId::OpenCodeGo,
    },
    KeyProvider {
        id: "xai",
        name: "xAI",
        credential: || ProviderId::XAi,
    },
];

/// What a provider's row is doing now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyWork {
    Saving,
    Resetting,
    Importing,
}

/// A provider's row: its field and what the runtime last said of its key.
pub struct KeyRow {
    pub provider: KeyProvider,
    pub field: Entity<Editor>,
    pub key: Option<ProviderKey>,
    pub work: Option<KeyWork>,
    pub error: Option<SharedString>,
    _subscription: Subscription,
}

impl std::fmt::Debug for KeyRow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The field may hold a key being typed: it stays out.
        f.debug_struct("KeyRow")
            .field("provider", &self.provider.id)
            .field("key", &self.key)
            .field("work", &self.work)
            .finish_non_exhaustive()
    }
}

impl KeyRow {
    pub(super) fn new(
        provider: KeyProvider,
        window: &mut Window,
        cx: &mut Context<LlmProvidersPage>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_masked(true, cx);
            editor.set_placeholder_text(ENTER_AN_API_KEY, window, cx);
            editor
        });
        let id = provider.id;
        let subscription = cx.subscribe(&field, move |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited)
                && let Some(row) = this.key_row_mut(id)
                && row.error.take().is_some()
            {
                cx.notify();
            }
        });
        Self {
            provider,
            field,
            key: None,
            work: None,
            error: None,
            _subscription: subscription,
        }
    }

    /// Whether the provider has a key now, from wherever it comes.
    pub fn configured(&self) -> bool {
        self.key
            .as_ref()
            .is_some_and(|key| matches!(key.found, Ok(Some(_))))
    }
}

impl LlmProvidersPage {
    pub(super) fn key_row_mut(&mut self, id: &str) -> Option<&mut KeyRow> {
        self.keys.iter_mut().find(|row| row.provider.id == id)
    }

    /// Reads the key of every provider again, as after any change of the providers.
    pub(super) fn reload_keys(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let read = self.host.spawn(async move {
            let mut keys = Vec::new();
            for provider in KEY_PROVIDERS {
                keys.push(runtime.provider_key(&provider.credential()).await);
            }
            (keys, runtime.missing_custom_keys().await)
        });
        self.key_read = Some(cx.spawn(async move |this, cx| {
            let Ok((keys, missing_custom_keys)) = read.await else {
                return;
            };
            this.update(cx, |this, cx| {
                for (row, key) in this.keys.iter_mut().zip(keys) {
                    row.key = Some(key);
                }
                this.missing_custom_keys = missing_custom_keys;
                this.keys_loaded = true;
                cx.notify();
            })
            .ok();
        }));
    }

    /// Keeps what the provider's field holds as its key.
    pub fn save_key(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.key_row_mut(id) else {
            return;
        };
        let key = row.field.read(cx).text(cx);
        if key.trim().is_empty() {
            row.error = Some(ENTER_AN_API_KEY.into());
            cx.notify();
            return;
        }
        row.field
            .update(cx, |field, cx| field.set_text("", window, cx));
        let provider = row.provider.credential();
        self.run_key(id, KeyWork::Saving, cx, move |runtime| async move {
            runtime
                .set_provider_key(&provider, &key)
                .await
                .map(drop)
                .map(Ok)
        });
    }

    /// Removes the provider's stored key ("Reset Key").
    pub fn reset_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.key_row_mut(id) else {
            return;
        };
        let provider = row.provider.credential();
        self.run_key(id, KeyWork::Resetting, cx, move |runtime| async move {
            runtime
                .reset_provider_key(&provider)
                .await
                .map(drop)
                .map(Ok)
        });
    }

    /// Keeps the value of the provider's environment variable as its key. Without a value, the
    /// `OpenCode` providers take the key of the `OpenCode` login, as the reference's.
    pub fn paste_env_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.key_row_mut(id) else {
            return;
        };
        let provider = row.provider.credential();
        self.run_key(id, KeyWork::Importing, cx, move |runtime| async move {
            if runtime.paste_env_key(&provider).await?.is_some() {
                return Ok(Ok(()));
            }
            if takes_opencode_key(&provider) {
                return Ok(if runtime.import_opencode_key(&provider).await? {
                    Ok(())
                } else {
                    Err(NO_EXISTING_OPENCODE_KEY.to_owned())
                });
            }
            let variable = provider.env_vars().first().copied().unwrap_or_default();
            Ok(Err(no_environment_variable(variable)))
        });
    }

    /// Keeps the key of the `OpenCode` login as the provider's key.
    pub fn import_opencode_key(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(row) = self.key_row_mut(id) else {
            return;
        };
        let provider = row.provider.credential();
        self.run_key(id, KeyWork::Importing, cx, move |runtime| async move {
            Ok(if runtime.import_opencode_key(&provider).await? {
                Ok(())
            } else {
                Err(NO_EXISTING_OPENCODE_KEY.to_owned())
            })
        });
    }

    fn run_key<F>(
        &mut self,
        id: &str,
        work: KeyWork,
        cx: &mut Context<Self>,
        operation: impl FnOnce(trama_runtime::Runtime) -> F,
    ) where
        F: Future<Output = Result<Result<(), String>, trama_runtime::RuntimeError>>
            + Send
            + 'static,
    {
        let Some(row) = self.key_row_mut(id) else {
            return;
        };
        if row.work.is_some() {
            return;
        }
        row.work = Some(work);
        row.error = None;
        cx.notify();
        let runtime = self.host.runtime().clone();
        let done = self.host.spawn(operation(runtime));
        let id = id.to_owned();
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                if let Some(row) = this.key_row_mut(&id) {
                    row.work = None;
                    row.error = match result {
                        Ok(Ok(Ok(()))) => None,
                        Ok(Ok(Err(refused))) => Some(refused.into()),
                        Ok(Err(error)) => Some(error.to_string().into()),
                        Err(error) => Some(error.to_string().into()),
                    };
                }
                this.reload_keys(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_key_row(row: &KeyRow, cx: &Context<Self>) -> impl IntoElement {
        let id = row.provider.id;
        let status = row.key.as_ref().map(|key| key_status(key, row.work));
        v_flex()
            .id(SharedString::from(format!("provider-key-{id}")))
            .debug_selector(move || format!("provider-key-{id}"))
            .py_3()
            .gap_2()
            .child(
                h_flex()
                    .gap_2()
                    .child(Label::new(API_KEY))
                    .when_some(status, |this, status| {
                        this.child(
                            div()
                                .debug_selector(move || format!("provider-key-status-{id}"))
                                .child(status),
                        )
                    }),
            )
            .child(Self::render_key_controls(row, cx))
            .when_some(row.error.clone(), |this, error| {
                this.child(
                    div()
                        .debug_selector(move || format!("provider-key-error-{id}"))
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
    }

    fn render_key_controls(row: &KeyRow, cx: &Context<Self>) -> impl IntoElement {
        let id = row.provider.id;
        let key = row.key.as_ref();
        let stored = key.is_some_and(|key| key.stored);
        let opencode = key.is_some_and(|key| key.opencode) && !stored;
        let credential = row.provider.credential();
        let can_paste = !credential.env_vars().is_empty() || takes_opencode_key(&credential);
        let busy = row.work.is_some();
        let mut controls = v_flex().gap_2();
        if row.configured() || stored {
            if stored {
                controls = controls.child(button(
                    format!("provider-key-reset-{id}"),
                    if row.work == Some(KeyWork::Resetting) {
                        RESETTING
                    } else {
                        RESET_KEY
                    },
                    busy,
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.reset_key(id, cx)),
                ));
            }
        } else {
            controls = controls.child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .key_context(KEY_FIELD_CONTEXT)
                            .debug_selector(move || format!("provider-key-field-{id}"))
                            .on_action(cx.listener(move |this, _: &menu::Confirm, window, cx| {
                                this.save_key(id, window, cx);
                            }))
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(crate::style::color(crate::style::BORDER_VARIANT))
                            .bg(crate::style::color(crate::style::ELEMENT_BACKGROUND))
                            .child(row.field.clone()),
                    )
                    .child(button(
                        format!("provider-key-save-{id}"),
                        SAVE_KEY,
                        busy,
                        cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.save_key(id, window, cx);
                        }),
                    )),
            );
        }
        if can_paste && !stored {
            controls = controls.child(button(
                format!("provider-key-paste-env-{id}"),
                PASTE_FROM_ENVIRONMENT,
                busy,
                cx.listener(move |this, _: &ClickEvent, _, cx| this.paste_env_key(id, cx)),
            ));
        }
        if opencode {
            controls = controls.child(
                h_flex()
                    .gap_2()
                    .child(button(
                        format!("provider-key-import-{id}"),
                        IMPORT_EXISTING_KEY,
                        busy,
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.import_opencode_key(id, cx);
                        }),
                    ))
                    .child(muted(IMPORT_DESCRIPTION)),
            );
        }
        controls
    }

    /// Focuses the provider's field, as the reference's link to a provider does.
    pub fn focus_key_field(&self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.keys.iter().find(|row| row.provider.id == id) {
            window.focus(&row.field.focus_handle(cx), cx);
        }
    }
}

/// Whether the provider takes the `OpenCode` login's key when its variable has none.
const fn takes_opencode_key(provider: &ProviderId) -> bool {
    matches!(provider, ProviderId::OpenCodeZen | ProviderId::OpenCodeGo)
}

/// The status beside the provider's name.
fn key_status(key: &ProviderKey, work: Option<KeyWork>) -> AnyElement {
    let text: SharedString = match (&key.found, work) {
        (_, Some(KeyWork::Saving | KeyWork::Importing)) => "Saving…".into(),
        (Ok(Some(Found::Environment(variable))), _) => {
            format!("{API_KEY_CONFIGURED} · {variable}").into()
        }
        (Ok(Some(Found::OpenCodeCli(_))), _) => format!("{API_KEY_CONFIGURED} · OpenCode").into(),
        (Ok(Some(_)), _) => API_KEY_CONFIGURED.into(),
        (Ok(None), _) => return div().into_any_element(),
        (Err(reason), _) => {
            return Label::new(reason.clone())
                .size(LabelSize::Small)
                .color(Color::Error)
                .into_any_element();
        }
    };
    Label::new(text)
        .size(LabelSize::Small)
        .color(Color::Success)
        .into_any_element()
}

fn button(
    id: String,
    label: &'static str,
    disabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let selector = id.clone();
    div().self_start().debug_selector(move || selector).child(
        Button::new(SharedString::from(id), label)
            .style(ButtonStyle::Outlined)
            .size(ButtonSize::Medium)
            .disabled(disabled)
            .on_click(on_click),
    )
}
