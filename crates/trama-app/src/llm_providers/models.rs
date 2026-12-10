//! What each provider of the page keeps of the model selector (#228).
//!
//! Its "Additional Models", which the selector lists beside the provider's catalog, and "Models
//! Shown in Picker", which hides some of its models from the selector, as the reference's
//! `ModelPreferencesView`.
//!
//! Both live in the instance's settings file, `model_picker.custom_models` and
//! `model_picker.hidden_models`, as the reference's `portable.model_picker`.

use std::path::Path;

use editor::Editor;
use gpui::{ClickEvent, Context, Entity, Window};
use serde_json::Value;
use trama_runtime::{CatalogSource, ModelSpec, edit_settings_file};
use ui::{ContextMenu, Disclosure, Divider, PopoverMenu, Switch, ToggleState, prelude::*};

use super::{LlmProvidersPage, muted};
use crate::model_picker_settings::{Favorite, ModelPickerSettings};

/// The reference's texts.
pub const ADDITIONAL_MODELS: &str = "Additional Models";
pub const ENTER_A_MODEL_ID_FROM_CATALOG: &str = "Enter a model ID from this provider's catalog.";
pub const ENTER_A_MODEL_ID: &str = "Enter a model ID.";
pub const ADD: &str = "Add";
pub const REMOVE: &str = "Remove";
pub const MODELS_SHOWN_IN_PICKER: &str = "Models Shown in Picker";
pub const ALL_SHOWN: &str = "All Shown";
pub const SOME_HIDDEN: &str = "Some Hidden";
pub const ALL_HIDDEN: &str = "All Hidden";
pub const CHOOSE_MODELS: &str =
    "Choose which of this provider's models appear in the model picker.";
pub const ALL_MODELS: &str = "All Models";
pub const FAST_MODEL: &str = "Fast Model";
pub const FAST_MODEL_DESCRIPTION: &str =
    "Used for generating thread titles, summaries, and Ask Trama";
pub const PARENT_MODEL: &str = "Parent Model";
pub const GLOBAL: &str = "Global";
pub const UNAVAILABLE: &str = "Unavailable";

/// The text of a provider's Fast model, from the value of the setting (L195).
pub fn fast_model_label(value: Option<&str>, source: Option<&CatalogSource>) -> String {
    match value {
        None | Some(trama_runtime::FAST_MODEL_UNAVAILABLE) => UNAVAILABLE.to_owned(),
        Some(trama_runtime::FAST_MODEL_PARENT) => PARENT_MODEL.to_owned(),
        Some(trama_runtime::FAST_MODEL_GLOBAL) => GLOBAL.to_owned(),
        Some(model) => source
            .and_then(|source| {
                source
                    .models
                    .iter()
                    .find(|listed| listed.spec.model == model)
            })
            .map_or_else(|| model.to_owned(), |listed| listed.name.clone()),
    }
}

/// The setting of the additional models.
pub const CUSTOM_MODELS_KEY: &str = "model_picker.custom_models";
/// The setting of the hidden models.
pub const HIDDEN_MODELS_KEY: &str = "model_picker.hidden_models";

/// How many of the provider's models the picker shows, as the reference's status.
pub const fn shown_status(total: usize, hidden: usize) -> &'static str {
    match hidden {
        0 => ALL_SHOWN,
        hidden if hidden >= total => ALL_HIDDEN,
        _ => SOME_HIDDEN,
    }
}

fn edit_list(file: &Path, key: &str, change: impl Fn(&mut Vec<Favorite>)) -> Result<(), String> {
    edit_settings_file(file, |root| {
        let picker = root
            .entry("model_picker")
            .or_insert_with(|| Value::Object(serde_json::Map::new()));
        if !picker.is_object() {
            *picker = Value::Object(serde_json::Map::new());
        }
        if let Value::Object(picker) = picker {
            let mut list: Vec<Favorite> = picker
                .get(key)
                .and_then(|value| serde_json::from_value(value.clone()).ok())
                .unwrap_or_default();
            change(&mut list);
            picker.insert(
                key.to_owned(),
                serde_json::to_value(list).unwrap_or(Value::Array(Vec::new())),
            );
        }
    })
    .map(drop)
}

/// The field of a provider's additional model.
pub struct AdditionalField {
    pub provider: String,
    pub field: Entity<Editor>,
    pub error: Option<SharedString>,
}

impl std::fmt::Debug for AdditionalField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdditionalField")
            .field("provider", &self.provider)
            .finish_non_exhaustive()
    }
}

impl AdditionalField {
    pub(super) fn new(
        provider: &str,
        window: &mut Window,
        cx: &mut Context<LlmProvidersPage>,
    ) -> Self {
        let field = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(ENTER_A_MODEL_ID_FROM_CATALOG, window, cx);
            editor
        });
        Self {
            provider: provider.to_owned(),
            field,
            error: None,
        }
    }
}

impl LlmProvidersPage {
    /// Reads the providers' models again, the hidden ones too, for the preferences.
    pub(super) fn reload_catalog(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let read = self
            .host
            .spawn(async move { runtime.provider_catalog().await });
        self.catalog_read = Some(cx.spawn(async move |this, cx| {
            let catalog = match read.await {
                Ok(Ok(catalog)) => catalog,
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the providers' models could not be read");
                    return;
                }
                Err(_) => return,
            };
            this.update(cx, |this, cx| {
                this.catalog = Some(catalog);
                this.picker = ModelPickerSettings::load(&this.host.runtime().instance().settings());
                cx.notify();
            })
            .ok();
        }));
    }

    fn settings_changed(&mut self, result: Result<(), String>, cx: &mut Context<Self>) -> bool {
        match result {
            Ok(()) => {
                self.picker = ModelPickerSettings::load(&self.host.runtime().instance().settings());
                self.host.runtime().notify_providers_changed();
                cx.notify();
                true
            }
            Err(error) => {
                tracing::warn!(%error, "the model picker settings could not be saved");
                self.settings_error = Some(error.into());
                cx.notify();
                false
            }
        }
    }

    /// Adds what the provider's field holds as an additional model.
    pub fn add_model(&mut self, provider: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(at) = self
            .additional
            .iter()
            .position(|field| field.provider == provider)
        else {
            return;
        };
        let model = self.additional[at]
            .field
            .read(cx)
            .text(cx)
            .trim()
            .to_owned();
        if model.is_empty() {
            self.additional[at].error = Some(ENTER_A_MODEL_ID.into());
            cx.notify();
            return;
        }
        self.additional[at].error = None;
        self.additional[at]
            .field
            .update(cx, |field, cx| field.set_text("", window, cx));
        let spec = ModelSpec::new(provider, &model);
        let file = self.host.runtime().instance().settings();
        let result = edit_list(&file, "custom_models", |list| {
            if !list.iter().any(|known| known.is(&spec)) {
                list.push(Favorite::of(&spec));
            }
        });
        self.settings_changed(result, cx);
    }

    /// Removes an additional model.
    pub fn remove_model(&mut self, spec: &ModelSpec, cx: &mut Context<Self>) {
        let file = self.host.runtime().instance().settings();
        let result = edit_list(&file, "custom_models", |list| {
            list.retain(|known| !known.is(spec));
        });
        self.settings_changed(result, cx);
    }

    /// Shows or hides one of the provider's models in the picker.
    pub fn set_model_shown(&mut self, spec: &ModelSpec, shown: bool, cx: &mut Context<Self>) {
        let file = self.host.runtime().instance().settings();
        let result = edit_list(&file, "hidden_models", |list| {
            list.retain(|known| !known.is(spec));
            if !shown {
                list.push(Favorite::of(spec));
            }
        });
        self.settings_changed(result, cx);
    }

    /// Shows or hides every model of the provider in the picker.
    pub fn set_all_shown(&mut self, provider: &str, shown: bool, cx: &mut Context<Self>) {
        let specs: Vec<ModelSpec> = self
            .source(provider)
            .map(|source| {
                source
                    .models
                    .iter()
                    .map(|model| model.spec.clone())
                    .collect()
            })
            .unwrap_or_default();
        let file = self.host.runtime().instance().settings();
        let result = edit_list(&file, "hidden_models", |list| {
            list.retain(|known| known.provider_id != provider);
            if !shown {
                list.extend(specs.iter().map(Favorite::of));
            }
        });
        self.settings_changed(result, cx);
    }

    /// Opens or closes the provider's "Models Shown in Picker".
    pub fn toggle_preferences(&mut self, provider: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(provider) {
            self.expanded.insert(provider.to_owned());
        }
        cx.notify();
    }

    /// What "Models Shown in Picker" says of the provider, once its models were read.
    pub fn shown_status(&self, provider: &str) -> Option<&'static str> {
        let source = self.source(provider)?;
        let hidden = source
            .models
            .iter()
            .filter(|model| self.hidden(&model.spec))
            .count();
        Some(shown_status(source.models.len(), hidden))
    }

    pub(super) fn has_source(&self, provider: &str) -> bool {
        self.source(provider).is_some()
    }

    fn source(&self, provider: &str) -> Option<&CatalogSource> {
        self.catalog
            .as_ref()?
            .sources
            .iter()
            .find(|source| source.id == provider)
    }

    fn hidden(&self, spec: &ModelSpec) -> bool {
        self.picker.hidden_models.iter().any(|known| known.is(spec))
    }

    pub(super) fn render_additional(&self, provider: &str, cx: &Context<Self>) -> AnyElement {
        let Some(field) = self
            .additional
            .iter()
            .find(|field| field.provider == provider)
        else {
            return div().into_any_element();
        };
        let id: SharedString = provider.to_owned().into();
        let added = self
            .picker
            .custom_models
            .iter()
            .filter(|known| known.provider_id == provider)
            .map(Favorite::spec);
        let add_id = id.clone();
        let confirm_id = id.clone();
        v_flex()
            .debug_selector({
                let id = id.clone();
                move || format!("additional-models-{id}")
            })
            .gap_2()
            .child(Label::new(ADDITIONAL_MODELS))
            .children(added.map(|spec| {
                let selector = format!("additional-model-remove-{}-{}", spec.provider, spec.model);
                h_flex()
                    .gap_2()
                    .child(Label::new(spec.model.clone()).size(LabelSize::Small))
                    .child(
                        div()
                            .debug_selector({
                                let selector = selector.clone();
                                move || selector
                            })
                            .child(
                                IconButton::new(SharedString::from(selector), IconName::Close)
                                    .icon_size(IconSize::Small)
                                    .tooltip(ui::Tooltip::text(REMOVE))
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                        this.remove_model(&spec, cx);
                                    })),
                            ),
                    )
            }))
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        div()
                            .key_context(super::keys::KEY_FIELD_CONTEXT)
                            .debug_selector({
                                let id = id.clone();
                                move || format!("additional-model-field-{id}")
                            })
                            .on_action(cx.listener(move |this, _: &menu::Confirm, window, cx| {
                                this.add_model(&confirm_id, window, cx);
                            }))
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(crate::style::color(crate::style::BORDER_VARIANT))
                            .bg(crate::style::color(crate::style::ELEMENT_BACKGROUND))
                            .child(field.field.clone()),
                    )
                    .child(
                        div()
                            .debug_selector({
                                let id = id.clone();
                                move || format!("additional-model-add-{id}")
                            })
                            .child(
                                Button::new(SharedString::from(format!("add-model-{id}")), ADD)
                                    .style(ButtonStyle::Outlined)
                                    .on_click(cx.listener(
                                        move |this, _: &ClickEvent, window, cx| {
                                            this.add_model(&add_id, window, cx);
                                        },
                                    )),
                            ),
                    ),
            )
            .when_some(field.error.clone(), |this, error| {
                this.child(
                    div()
                        .debug_selector(move || format!("additional-model-error-{id}"))
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_preferences(
        &self,
        provider: &str,
        name: &str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(source) = self.source(provider) else {
            return div().into_any_element();
        };
        let id: SharedString = provider.to_owned().into();
        let total = source.models.len();
        let hidden = source
            .models
            .iter()
            .filter(|model| self.hidden(&model.spec))
            .count();
        let expanded = self.expanded.contains(provider);
        let toggle_id = id.clone();
        let all_id = id.clone();
        let header = h_flex()
            .id(SharedString::from(format!("model-preferences-{id}")))
            .debug_selector({
                let id = id.clone();
                move || format!("model-preferences-{id}")
            })
            .gap_2()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_preferences(&toggle_id, cx);
            }))
            .child(Disclosure::new(
                SharedString::from(format!("disclosure-{id}")),
                expanded,
            ))
            .child(Label::new(MODELS_SHOWN_IN_PICKER))
            .child(div().flex_1())
            .child(
                div()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("model-preferences-status-{id}")
                    })
                    .child(muted(shown_status(total, hidden))),
            );
        let mut column = v_flex().gap_2().child(header);
        if expanded {
            let all_shown = hidden == 0;
            column = column
                .child(self.render_fast_model(source, cx))
                .child(Divider::horizontal_dashed())
                .child(muted(CHOOSE_MODELS))
                .child(
                    h_flex()
                        .justify_between()
                        .child(Label::new(ALL_MODELS).size(LabelSize::Small))
                        .child(
                            div()
                                .debug_selector({
                                    let id = id.clone();
                                    move || format!("model-preferences-all-{id}")
                                })
                                .child(
                                    Switch::new(
                                        SharedString::from(format!("all_models_visibility_{id}")),
                                        toggle(all_shown),
                                    )
                                    .label(format!("Show all {name} models in the model picker"))
                                    .on_click(cx.listener(
                                        move |this, state: &ToggleState, _, cx| {
                                            this.set_all_shown(
                                                &all_id,
                                                *state == ToggleState::Selected,
                                                cx,
                                            );
                                        },
                                    )),
                                ),
                        ),
                )
                .child(Divider::horizontal_dashed())
                .children(
                    source
                        .models
                        .iter()
                        .map(|model| self.render_model_switch(model, cx)),
                );
        }
        column.into_any_element()
    }

    /// The provider's Fast model (L195): the dropdown of the reference's `fast-model` row, with
    /// Parent Model, Global, Unavailable and the provider's models.
    fn render_fast_model(&self, source: &CatalogSource, _cx: &Context<Self>) -> impl IntoElement {
        let id = source.id.clone();
        let label = self.fast_model_label(&id);
        let choices: Vec<(String, String)> = [
            (
                PARENT_MODEL.to_owned(),
                trama_runtime::FAST_MODEL_PARENT.to_owned(),
            ),
            (
                GLOBAL.to_owned(),
                trama_runtime::FAST_MODEL_GLOBAL.to_owned(),
            ),
            (
                UNAVAILABLE.to_owned(),
                trama_runtime::FAST_MODEL_UNAVAILABLE.to_owned(),
            ),
        ]
        .into_iter()
        .chain(
            source
                .models
                .iter()
                .map(|model| (model.name.clone(), model.spec.model.clone())),
        )
        .collect();
        let page = self.weak.clone();
        let provider = id.clone();
        h_flex()
            .gap_4()
            .justify_between()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap_0p5()
                    .child(Label::new(FAST_MODEL).size(LabelSize::Small))
                    .child(muted(FAST_MODEL_DESCRIPTION)),
            )
            .child(
                div()
                    .debug_selector({
                        let id = id.clone();
                        move || format!("fast-model-{id}")
                    })
                    .child(
                        PopoverMenu::new(SharedString::from(format!("fast-model-{id}")))
                            .trigger(
                                Button::new(
                                    SharedString::from(format!("fast-model-trigger-{id}")),
                                    label,
                                )
                                .style(ButtonStyle::Outlined),
                            )
                            .menu(move |window, cx| {
                                let page = page.clone();
                                let provider = provider.clone();
                                let choices = choices.clone();
                                Some(ContextMenu::build(window, cx, move |mut menu, _, _| {
                                    for (name, value) in choices {
                                        let (page, provider) = (page.clone(), provider.clone());
                                        menu = menu.entry(name, None, move |_, cx| {
                                            page.update(cx, |page, cx| {
                                                page.set_fast_model(&provider, Some(&value), cx);
                                            })
                                            .ok();
                                        });
                                    }
                                    menu
                                }))
                            }),
                    ),
            )
    }

    /// Keeps the provider's Fast model, `None` to remove it (L195).
    pub fn set_fast_model(&mut self, provider: &str, value: Option<&str>, cx: &mut Context<Self>) {
        let file = self.host.runtime().instance().settings();
        let value = value.map(|value| Value::String(value.to_owned()));
        let result = edit_settings_file(&file, |root| {
            let preferences = root
                .entry("model_preferences")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !preferences.is_object() {
                *preferences = Value::Object(serde_json::Map::new());
            }
            let Value::Object(preferences) = preferences else {
                return;
            };
            let roles = preferences
                .entry("provider_roles")
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !roles.is_object() {
                *roles = Value::Object(serde_json::Map::new());
            }
            let Value::Object(roles) = roles else {
                return;
            };
            let entry = roles
                .entry(provider.to_owned())
                .or_insert_with(|| Value::Object(serde_json::Map::new()));
            if !entry.is_object() {
                *entry = Value::Object(serde_json::Map::new());
            }
            if let Value::Object(entry) = entry {
                match &value {
                    Some(value) => {
                        entry.insert("fast".to_owned(), value.clone());
                    }
                    None => {
                        entry.remove("fast");
                    }
                }
            }
        })
        .map(drop);
        self.settings_changed(result, cx);
    }

    /// The provider's Fast model as the page shows it.
    pub fn fast_model_label(&self, provider: &str) -> String {
        let file = self.host.runtime().instance().settings();
        let value = trama_runtime::Settings::load([(trama_runtime::SettingsScope::Instance, file)])
            .ok()
            .and_then(|settings| {
                trama_runtime::fast_model(&settings, provider)
                    .ok()
                    .flatten()
            });
        fast_model_label(value.as_deref(), self.source(provider))
    }

    /// A model of the provider, with its switch in the picker.
    fn render_model_switch(
        &self,
        model: &trama_runtime::CatalogModel,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let spec = model.spec.clone();
        let selector = format!("model-shown-{}-{}", spec.provider, spec.model);
        let shown = !self.hidden(&spec);
        h_flex()
            .justify_between()
            .child(Label::new(model.name.clone()).size(LabelSize::Small))
            .child(
                div()
                    .debug_selector({
                        let selector = selector.clone();
                        move || selector
                    })
                    .child(
                        Switch::new(SharedString::from(selector), toggle(shown)).on_click(
                            cx.listener(move |this, state: &ToggleState, _, cx| {
                                this.set_model_shown(&spec, *state == ToggleState::Selected, cx);
                            }),
                        ),
                    ),
            )
    }
}

const fn toggle(on: bool) -> ToggleState {
    if on {
        ToggleState::Selected
    } else {
        ToggleState::Unselected
    }
}
