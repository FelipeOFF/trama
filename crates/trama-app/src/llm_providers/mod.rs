//! The page Settings › LLM Providers (#228, L146, L173), as the reference's
//! `llm_providers_settings_page`.
//!
//! Its sections, from the top, as the reference's: a subsection per built-in provider, with its
//! API key ([`keys`]) and its "Models Shown in Picker" ([`models`]). `OpenRouter` also has
//! "Additional Models". Subscriptions and local servers have "Models Shown in Picker".
//!
//! The keys go to the instance's encrypted credentials through the runtime; everything else the
//! page changes goes to the instance's settings file, so the agent can read and change it too.
//! Each change tells the instance that the providers changed, and the model selector of every
//! open thread reads its catalog again at once.

pub mod agents;
pub mod custom;
pub mod fields;
pub mod keys;
pub mod models;

use std::collections::HashSet;
use std::sync::Arc;

use gpui::{Context, Entity, Task, Window, px};
use tokio::sync::broadcast::error::RecvError;
use trama_runtime::{AgentState, InstanceEvent, LocalServerState, ModelCatalog};
use ui::{ContextMenu, Divider, prelude::*};

use crate::Host;
use crate::settings_window::LLM_PROVIDERS;
use crate::style::{self, color};

pub use keys::{KEY_PROVIDERS, KeyRow};
pub use models::AdditionalField;

use crate::model_picker_settings::ModelPickerSettings;

/// The page.
pub struct LlmProvidersPage {
    host: Arc<Host>,
    keys: Vec<KeyRow>,
    keys_loaded: bool,
    key_read: Option<Task<()>>,
    /// Every model of the providers, the hidden ones too, once read.
    catalog: Option<ModelCatalog>,
    catalog_read: Option<Task<()>>,
    picker: ModelPickerSettings,
    additional: AdditionalField,
    /// The providers whose "Models Shown in Picker" is open.
    expanded: HashSet<String>,
    /// Why the last change of the settings file failed.
    settings_error: Option<SharedString>,
    custom: Vec<custom::CustomEntry>,
    missing_custom_keys: Vec<String>,
    custom_removals: HashSet<String>,
    /// The agents of Agent Connections, as the runtime last told them.
    agents: Vec<AgentState>,
    local_servers: Vec<LocalServerState>,
    /// The agent whose switch or sign-in failed, and why.
    agent_error: Option<(String, SharedString)>,
    /// The sign-in of an agent while its terminal runs (L194).
    sign_in: Option<agents::SignIn>,
    sign_in_start: Option<Task<()>>,
    /// The form of a custom provider, in place of the page while it is open.
    form: Option<custom::CustomForm>,
    /// The fields of the `OpenRouter` and of the Copilot.
    fields: fields::ProviderFields,
    /// The page itself, for the menus that change it.
    weak: gpui::WeakEntity<Self>,
    /// The menus of "Add Provider" and of the API mode.
    menus: (Entity<ContextMenu>, Entity<ContextMenu>),
    _events: Task<()>,
}

impl LlmProvidersPage {
    pub(crate) fn new(host: Arc<Host>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let keys = KEY_PROVIDERS
            .into_iter()
            .map(|provider| KeyRow::new(provider, window, cx))
            .collect();
        let additional = AdditionalField::new(window, cx);
        let events = Self::follow_instance(&host, cx);
        let picker = ModelPickerSettings::load(&host.runtime().instance().settings());
        let menus = Self::custom_menus(window, cx);
        let fields = fields::ProviderFields::new(&host.runtime().instance().settings(), window, cx);
        let custom = custom::custom_entries(&host.runtime().instance().settings());
        let mut page = Self {
            host,
            keys,
            keys_loaded: false,
            key_read: None,
            catalog: None,
            catalog_read: None,
            picker,
            additional,
            expanded: HashSet::new(),
            settings_error: None,
            custom,
            missing_custom_keys: Vec::new(),
            custom_removals: HashSet::new(),
            agents: Vec::new(),
            local_servers: Vec::new(),
            agent_error: None,
            sign_in: None,
            sign_in_start: None,
            form: None,
            fields,
            weak: cx.entity().downgrade(),
            menus,
            _events: events,
        };
        page.reload(cx);
        page.reload_agents(cx);
        page
    }

    /// Reads the page again when the providers or the agents change, here or anywhere else in
    /// this runtime.
    fn follow_instance(host: &Host, cx: &Context<Self>) -> Task<()> {
        let mut events = host.runtime().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let mut terminal = None;
                let (providers, agents) = match events.recv().await {
                    Ok(InstanceEvent::ProvidersChanged) => (true, false),
                    Ok(InstanceEvent::AgentsChanged | InstanceEvent::LocalModelServersChanged) => {
                        (false, true)
                    }
                    Ok(InstanceEvent::TerminalsChanged { thread }) => {
                        terminal = Some(thread);
                        (false, false)
                    }
                    Err(RecvError::Lagged(_)) => (true, true),
                    Ok(_) => (false, false),
                    Err(RecvError::Closed) => break,
                };
                let updated = this.update(cx, |this, cx| {
                    if let Some(thread) = terminal
                        .or_else(|| (providers && agents).then_some(this.sign_in.as_ref()?.thread))
                    {
                        this.sign_in_changed(thread, cx);
                    }
                    if providers {
                        this.reload_custom();
                        this.reload(cx);
                    }
                    if agents || providers {
                        this.reload_agents(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
    }

    /// The fields of the `OpenRouter` and of the Copilot.
    pub const fn fields(&self) -> &fields::ProviderFields {
        &self.fields
    }

    /// The agents of Agent Connections.
    pub fn agent_states(&self) -> &[AgentState] {
        &self.agents
    }

    /// The last error of an action on an agent of Agent Connections, with the agent's id.
    pub fn agent_error(&self) -> Option<(&str, &str)> {
        self.agent_error
            .as_ref()
            .map(|(id, error)| (id.as_str(), error.as_ref()))
    }

    /// Reads the keys and the providers' models again.
    fn reload(&mut self, cx: &Context<Self>) {
        self.reload_keys(cx);
        self.reload_catalog(cx);
    }

    /// The custom providers of the settings.
    pub fn custom_providers(&self) -> &[custom::CustomEntry] {
        &self.custom
    }

    /// The form of a custom provider, while it is open.
    pub const fn custom_form(&self) -> Option<&custom::CustomForm> {
        self.form.as_ref()
    }

    /// Whether the providers' models were read once.
    pub const fn catalog_loaded(&self) -> bool {
        self.catalog.is_some()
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

impl LlmProvidersPage {
    /// A built-in provider's subsection: its key, its additional models and its models in the
    /// picker, with a line between them.
    fn render_key_provider(&self, row: &KeyRow, cx: &Context<Self>) -> impl IntoElement {
        let id = row.provider.id;
        let source_id = row.provider.catalog_id();
        v_flex()
            .debug_selector(move || format!("llm-provider-{id}"))
            .child(section_header(row.provider.name))
            .child(Self::render_key_row(row, cx))
            .when(id == "openrouter", |this| {
                this.child(Divider::horizontal())
                    .child(div().py_3().child(self.render_openrouter_fields(cx)))
                    .child(Divider::horizontal())
                    .child(div().py_3().child(self.render_additional(cx)))
            })
            .when(self.has_source(source_id), |this| {
                this.child(Divider::horizontal()).child(
                    div()
                        .py_3()
                        .child(self.render_preferences(source_id, row.provider.name, cx)),
                )
            })
    }

    /// The GitHub Copilot's subsection: its GitHub Enterprise URL, which its login reads, and its
    /// models in the picker once it is signed in.
    fn render_copilot(&self, cx: &Context<Self>) -> impl IntoElement {
        let name = trama_runtime::source_name(COPILOT);
        v_flex()
            .debug_selector(|| format!("llm-provider-{COPILOT}"))
            .child(section_title(&name))
            .child(div().py_3().child(self.render_copilot_fields(cx)))
            .when(self.has_source(COPILOT), |this| {
                this.child(Divider::horizontal()).child(
                    div()
                        .py_3()
                        .child(self.render_preferences(COPILOT, &name, cx)),
                )
            })
    }

    /// The subsection of a source that is not a built-in provider with a key, as a
    /// subscription or a local server: its models in the picker.
    fn render_other_source(&self, id: &str, name: &str, cx: &Context<Self>) -> impl IntoElement {
        let selector = format!("llm-provider-{id}");
        v_flex()
            .debug_selector(move || selector)
            .child(div().pb_1().child(section_title(name)))
            .child(div().py_3().child(self.render_preferences(id, name, cx)))
    }
}

/// The GitHub Copilot's provider id.
const COPILOT: &str = "copilot";

/// The title of a source's subsection, with a name that is not static.
fn section_title(name: &str) -> impl IntoElement {
    div()
        .w_full()
        .pb_1()
        .border_b_1()
        .border_color(color(style::BORDER_VARIANT))
        .font_family(".ZedMono")
        .text_size(px(13.))
        .text_color(color(style::TEXT_MUTED))
        .child(name.to_owned())
}

impl Render for LlmProvidersPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let providers = self
            .keys
            .iter()
            .map(|row| self.render_key_provider(row, cx).into_any_element())
            .collect::<Vec<_>>();
        let others = self
            .catalog
            .iter()
            .flat_map(|catalog| &catalog.sources)
            .filter(|source| {
                !KEY_PROVIDERS
                    .iter()
                    .any(|key| key.catalog_id() == source.id)
            })
            .filter(|source| !self.custom.iter().any(|entry| entry.id == source.id))
            .filter(|source| source.id != COPILOT)
            .map(|source| {
                self.render_other_source(&source.id, &source.name, cx)
                    .into_any_element()
            })
            .collect::<Vec<_>>();
        let page = v_flex()
            .id("settings-page-llm-providers")
            .debug_selector(|| "settings-page-llm-providers".to_owned())
            .key_context("LlmProvidersSettingsPage")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .px_8()
            .pt_10()
            .pb_8()
            .gap_6();
        if let Some(form) = &self.form {
            return page.child(self.render_form(form, cx));
        }
        page.child(Headline::new(LLM_PROVIDERS).size(HeadlineSize::Large))
            .child(self.render_agents(cx))
            .when_some(self.settings_error.clone(), |this, error| {
                this.child(
                    div()
                        .debug_selector(|| "llm-providers-settings-error".to_owned())
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
            })
            .children(providers)
            .child(self.render_copilot(cx))
            .children(others)
            .child(self.render_custom(cx))
    }
}
