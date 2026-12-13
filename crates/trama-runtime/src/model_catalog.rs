//! The catalog of the composer bar's model selector (#151): one list with the models of the
//! providers and of the external agents, as the reference's picker groups them ("Models",
//! "Claude Agent (ACP)", "Other Agents"). Choosing one is asking for it in the next prompt.

use std::time::Duration;

use futures_util::StreamExt as _;
use futures_util::stream::FuturesUnordered;
use tokio::sync::mpsc::UnboundedSender;
use trama_core::external::{ConfigCategory, ConfigOption, ConfigValue};
use trama_core::{Effort, ThreadId};
use trama_db::{AgentOptionValue, ModelPreferences};

use crate::known_agents::KNOWN_AGENTS;
use crate::{ModelSpec, Runtime, RuntimeError, Settings, agents, providers};

/// The models of a provider that the settings of the model picker name, as the reference's
/// `portable.model_picker`: `{ "provider_id", "model_id" }`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
struct PickerModel {
    provider_id: String,
    model_id: String,
}

/// The models Settings › LLM Providers adds to the picker and hides from it (#228).
#[derive(Debug, Default)]
struct PickerModels {
    hidden: Vec<PickerModel>,
}

impl PickerModels {
    fn list(settings: &Settings, key: &str) -> Vec<PickerModel> {
        settings
            .get::<Vec<PickerModel>>(key)
            .unwrap_or_else(|error| {
                tracing::warn!(%error, key, "a model picker list could not be read");
                None
            })
            .unwrap_or_default()
    }

    /// A list that cannot be read counts as empty, with a warning in the log.
    fn read(settings: &Settings) -> Self {
        Self {
            hidden: Self::list(settings, "model_picker.hidden_models"),
        }
    }

    /// Leaves out the explicitly hidden models when building the picker.
    fn apply(&self, source: &mut CatalogSource, hide: bool) {
        if hide {
            source.models.retain(|model| {
                !self.hidden.iter().any(|hidden| {
                    hidden.provider_id == model.spec.provider && hidden.model_id == model.spec.model
                })
            });
        }
    }
}

/// The reference's name of an agent's own model, when the agent offers no choice.
pub const AGENT_CONFIGURED_MODEL: &str = "Agent-configured model";

/// The models of the providers and of the external agents the thread can switch to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelCatalog {
    /// The providers, then the known agents that are on, in their order, then the declared agents
    /// that are on.
    pub sources: Vec<CatalogSource>,
}

impl ModelCatalog {
    /// The model with this spec, if the catalog lists it.
    pub fn find(&self, spec: &ModelSpec) -> Option<&CatalogModel> {
        self.sources
            .iter()
            .flat_map(|source| &source.models)
            .find(|model| model.spec.provider == spec.provider && model.spec.model == spec.model)
    }
}

/// A provider or an external agent, with its models.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogSource {
    /// The provider's or the agent's id, as in `provider/model-id`.
    pub id: String,
    /// The name to show: the reference's name of a built-in provider, as "`ChatGPT` Subscription"
    /// and "Grok" (#226), or of a known agent, as "Codex"; the id of any other source.
    pub name: String,
    /// Whether it is an external agent, which runs the whole turn.
    pub agent: bool,
    pub models: Vec<CatalogModel>,
    /// Why its models could not be listed, as a catalog that failed, an agent that did not
    /// start or a source that did not answer within `model_picker.load_timeout` (#237).
    pub failure: Option<String>,
    /// Whether its models are still on their way (#237), as the reference's "Loading models".
    pub loading: bool,
}

impl CatalogSource {
    /// A source whose models are on their way.
    fn loading(id: &str, name: String, agent: bool) -> Self {
        Self {
            id: id.to_owned(),
            name,
            agent,
            models: Vec::new(),
            failure: None,
            loading: true,
        }
    }
}

/// The key of `model_picker.load_timeout`, the seconds each source of the model selector has to
/// list its models (#237).
const LOAD_TIMEOUT: [&str; 2] = ["model_picker", "load_timeout"];

/// The default of `model_picker.load_timeout`, in seconds.
const DEFAULT_LOAD_TIMEOUT: u64 = 30;

/// How long each source of the catalog has to list its models.
fn load_timeout(settings: &Settings) -> Duration {
    let seconds = settings
        .get_at::<u64>(&LOAD_TIMEOUT)
        .ok()
        .flatten()
        .unwrap_or(DEFAULT_LOAD_TIMEOUT);
    Duration::from_secs(seconds)
}

/// A model the selector offers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct CatalogModel {
    pub spec: ModelSpec,
    /// The name to show.
    pub name: String,
    /// The context window, when the catalog tells it.
    pub context_window: Option<u64>,
    /// The levels of thinking effort the model takes, from the lowest, which the effort menu
    /// lists (#183); empty in a model without levels, whose menu hides.
    pub efforts: Vec<Effort>,
    /// The effort the turn asks for when the person chooses none.
    pub default_effort: Option<Effort>,
    /// What the agent says of its choice, as the model its `default` choice runs on (L187).
    pub description: Option<String>,
}

impl CatalogModel {
    const fn new(spec: ModelSpec, name: String, context_window: Option<u64>) -> Self {
        Self {
            spec,
            name,
            context_window,
            efforts: Vec::new(),
            default_effort: None,
            description: None,
        }
    }

    /// A choice of model the external agent `agent` offers, with what it says of it.
    fn offered(agent: &str, choice: trama_core::external::ConfigChoice) -> Self {
        Self {
            description: choice.description,
            ..Self::new(ModelSpec::new(agent, &choice.value), choice.name, None)
        }
    }
}

/// The levels of thinking effort of a model, for the effort menu (#183).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelEfforts {
    /// The levels the model takes, from the lowest; empty in a model without levels.
    pub levels: Vec<Effort>,
    /// The level the turn asks for when the person chooses none.
    pub default: Option<Effort>,
}

/// The default model and the thread's preferences for the composer (L187, L190).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadDefaultModel {
    /// The model the default resolves to now: the `model` setting, or the H17 order; none when
    /// the setting is not a model.
    pub model: Option<ModelSpec>,
    pub preferences: ModelPreferences,
}

impl ThreadDefaultModel {
    /// Whether each turn without an explicit model follows the default.
    pub const fn follows(&self) -> bool {
        self.preferences.follows
    }

    /// The selected effort for this model, before the catalog's own default.
    pub fn effort_for(&self, spec: &ModelSpec, levels: &[Effort]) -> Option<Effort> {
        crate::model::EffortPreference::for_model(&self.preferences, spec, self.model.as_ref())
            .resolve(spec.effort, levels)
    }
}

impl Runtime {
    /// The config options of the external agent `provider` for the thread (#183): the mode, the
    /// thinking level and the others it announces, without its model, which the model selector
    /// lists; each with the value the thread chose, if any, as the current one. A provider of the
    /// native agent, or an agent that did not start, has none.
    pub async fn agent_options(
        &self,
        thread: ThreadId,
        provider: &str,
    ) -> Result<Vec<ConfigOption>, RuntimeError> {
        let owned = provider.to_owned();
        let (root, workspace_root, chosen) = self
            .inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                let root = db.checkout(record.checkout_id)?.root;
                Ok((
                    root,
                    db.workspace_root(record.workspace_id)?,
                    db.agent_options(thread, &owned)?,
                ))
            })
            .await?;
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        let offered = self
            .inner
            .agents
            .offered_options(thread, provider, (&settings, &root), true)
            .await;
        let Ok(Some(mut options)) = offered else {
            return Ok(Vec::new());
        };
        options.retain(|option| option.category != Some(ConfigCategory::Model));
        for option in &mut options {
            let Some((_, value)) = chosen.iter().find(|(id, _)| *id == option.config_id) else {
                continue;
            };
            match (&mut option.value, value) {
                (ConfigValue::Select { current_value, .. }, AgentOptionValue::Select(value)) => {
                    current_value.clone_from(value);
                }
                (ConfigValue::Boolean { current_value }, AgentOptionValue::Boolean(value)) => {
                    *current_value = *value;
                }
                _ => {}
            }
        }
        Ok(options)
    }

    /// Keeps the value the thread chose for an option of the external agent `provider` (#183),
    /// which goes to an open session now, or is applied before the next prompt when it opens.
    pub async fn set_agent_option(
        &self,
        thread: ThreadId,
        provider: &str,
        config_id: &str,
        value: AgentOptionValue,
    ) -> Result<(), RuntimeError> {
        let (provider_id, config_key, chosen) =
            (provider.to_owned(), config_id.to_owned(), value.clone());
        self.inner
            .db
            .run(move |db| db.set_agent_option(thread, &provider_id, &config_key, &chosen))
            .await?;
        if let Some(session) = self.inner.agents.open_session(thread, provider) {
            crate::acp_turn::apply_option(&session, config_id, &value).await;
        }
        Ok(())
    }

    /// Puts the thread on the default model (L187): each turn without a model asked runs on the
    /// `model` setting, or on the H17 order, as it stands then, until a prompt asks for a model.
    pub async fn use_default_model(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.set_model_follows_default(thread, true))
            .await?;
        Ok(())
    }

    /// Remembers the effort of this model without changing which model the thread uses (L190).
    pub async fn set_model_effort(
        &self,
        thread: ThreadId,
        spec: &ModelSpec,
        effort: Option<Effort>,
    ) -> Result<(), RuntimeError> {
        let mut model = spec.model_ref();
        model.effort = effort;
        self.inner
            .db
            .run(move |db| db.set_model_effort(thread, &model))
            .await?;
        Ok(())
    }

    /// The current default model and the thread's preferences (L187, L190).
    pub async fn thread_default_model(
        &self,
        thread: ThreadId,
    ) -> Result<ThreadDefaultModel, RuntimeError> {
        let (workspace_root, preferences) = self
            .inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                Ok((
                    db.workspace_root(record.workspace_id)?,
                    db.model_preferences(thread)?,
                ))
            })
            .await?;
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        let model = match crate::model::choose(&self.inner.providers, &settings, None, None).await {
            Ok(chosen) => Some(chosen.spec),
            Err(error) => {
                tracing::warn!(%thread, %error, "the default model could not be resolved");
                None
            }
        };
        Ok(ThreadDefaultModel { model, preferences })
    }

    /// The levels of thinking effort of a provider's model, as its catalog tells them (#183): the
    /// last listing of the provider, which this asks again when there is none. An agent's model,
    /// a model the catalog does not list or a catalog that fails has no levels.
    pub async fn model_efforts(
        &self,
        thread: ThreadId,
        spec: &ModelSpec,
    ) -> Result<ModelEfforts, RuntimeError> {
        let workspace_root = self
            .inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                db.workspace_root(record.workspace_id)
            })
            .await?;
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        let models = self
            .inner
            .providers
            .chat_models(&spec.provider, &settings)
            .await
            .unwrap_or_default();
        Ok(models
            .into_iter()
            .find(|model| model.id == spec.model)
            .filter(|model| model.thinking == trama_llm::ThinkingMode::Adaptive)
            .map(|model| ModelEfforts {
                levels: model.efforts,
                default: model.default_effort,
            })
            .unwrap_or_default())
    }

    /// Looks for the local model servers again, with the thread's settings, as each opening of
    /// the model selector does (L185). The catalog keeps the last models of a server until the
    /// probe ends, a server that stopped leaves it, and a probe under way is shared.
    pub async fn reprobe_local_servers(&self, thread: ThreadId) {
        let settings = async {
            let workspace_root = self
                .inner
                .db
                .run(move |db| {
                    let record = db.thread(thread)?;
                    db.workspace_root(record.workspace_id)
                })
                .await?;
            self.inner.live_settings(workspace_root.as_deref())
        };
        match settings.await {
            Ok(settings) => self.inner.providers.probe_local_servers(&settings).await,
            Err(error) => {
                tracing::warn!(%thread, %error, "the local model servers were not probed again");
            }
        }
    }

    /// The default model of the built-in provider `id` from its catalog, once it has a
    /// credential, with the instance's settings: the model the onboarding makes the default when
    /// the person signs in to the provider there (#214). Another id, or a provider without a
    /// credential, gives none.
    pub async fn provider_default_model(
        &self,
        id: &str,
    ) -> Result<Option<ModelSpec>, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        self.inner.providers.provider_default(id, &settings).await
    }

    /// The models the thread can switch to (#151): the conversing models of the providers with a
    /// credential and of the custom providers, and the models each external agent that is on
    /// offers (L143). A known agent the person also declared is listed once, as declared.
    pub async fn model_catalog(&self, thread: ThreadId) -> Result<ModelCatalog, RuntimeError> {
        self.read_model_catalog(thread, None, None).await
    }

    /// Reloads only the requested source, if the thread still lists it.
    pub async fn retry_model_catalog(
        &self,
        thread: ThreadId,
        source: &str,
    ) -> Result<ModelCatalog, RuntimeError> {
        self.read_model_catalog(thread, Some(source), None).await
    }

    /// Reads the catalog as [`Runtime::model_catalog`] does, or just the source in `retry`, and sends
    /// it to `updates` as it fills (#237): first with every source loading, then again each time
    /// a source lists its models, fails, or runs out of `model_picker.load_timeout`.
    pub async fn watch_model_catalog(
        &self,
        thread: ThreadId,
        retry: Option<&str>,
        updates: UnboundedSender<ModelCatalog>,
    ) -> Result<ModelCatalog, RuntimeError> {
        tokio::select! {
            result = self.read_model_catalog(thread, retry, Some(&updates)) => result,
            () = updates.closed() => Ok(ModelCatalog::default()),
        }
    }

    /// The providers' sources of the instance's settings with every model, the hidden ones too,
    /// and no agent: what Settings › LLM Providers lists in "Models Shown in Picker" (#228).
    pub async fn provider_catalog(&self) -> Result<ModelCatalog, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        Ok(ModelCatalog {
            sources: self.provider_sources(&settings, false).await,
        })
    }

    /// The provider catalogs, excluding the models "Models Shown in Picker" hides
    /// (`model_picker.hidden_models`) when building the picker.
    async fn provider_sources(&self, settings: &Settings, hide: bool) -> Vec<CatalogSource> {
        let preferences = PickerModels::read(settings);
        let mut sources = Vec::new();
        for id in self.provider_ids(settings).await {
            let mut source = self.provider_source(id, settings).await;
            preferences.apply(&mut source, hide);
            sources.push(source);
        }
        sources
    }

    /// The providers the selector lists, in the reference's order of the sources (L183): the
    /// subscriptions before the keys, each in the order of the built-in providers, then the
    /// custom ones and the local servers. The default model keeps its own order (H17).
    async fn provider_ids(&self, settings: &Settings) -> Vec<String> {
        let mut ids = self.inner.providers.listed(settings).await;
        ids.sort_by_key(|id| !providers::is_subscription(id));
        ids
    }

    /// A provider with the models of its catalog, or why they could not be listed.
    async fn provider_source(&self, id: String, settings: &Settings) -> CatalogSource {
        let models = self.inner.providers.chat_models(&id, settings).await;
        let name = providers::source_name(&id);
        match models {
            Ok(models) => CatalogSource {
                models: models
                    .into_iter()
                    .map(|model| {
                        let adaptive = model.thinking == trama_llm::ThinkingMode::Adaptive;
                        CatalogModel {
                            efforts: if adaptive { model.efforts } else { Vec::new() },
                            default_effort: model.default_effort.filter(|_| adaptive),
                            ..CatalogModel::new(
                                ModelSpec::new(&id, &model.id),
                                model.display_name,
                                model.context_window,
                            )
                        }
                    })
                    .collect(),
                id,
                name,
                agent: false,
                failure: None,
                loading: false,
            },
            Err(failure) => CatalogSource {
                id,
                name,
                agent: false,
                models: Vec::new(),
                failure: Some(failure),
                loading: false,
            },
        }
    }

    /// The catalog of the thread's settings: each source loads apart and at once, with
    /// `model_picker.load_timeout` to list its models (#237), and a source that ran out of it
    /// fails with the reason. `updates` gets the catalog as it fills.
    async fn read_model_catalog(
        &self,
        thread: ThreadId,
        retry: Option<&str>,
        updates: Option<&UnboundedSender<ModelCatalog>>,
    ) -> Result<ModelCatalog, RuntimeError> {
        let (root, workspace_root) = self
            .inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                let root = db.checkout(record.checkout_id)?.root;
                Ok((root, db.workspace_root(record.workspace_id)?))
            })
            .await?;
        let settings = self.inner.live_settings(workspace_root.as_deref())?;
        let timeout = load_timeout(&settings);
        let preferences = PickerModels::read(&settings);
        let known = KNOWN_AGENTS.iter().map(|agent| agent.id.to_owned());
        let declared = agents::ids(&settings)
            .into_iter()
            .filter(|id| matches!(agents::declared(&settings, id), Ok(Some(_))));
        let agents: Vec<String> = known
            .chain(declared)
            .filter(|id| crate::known_agents::enabled(&settings, id))
            .collect();
        let providers = self.provider_ids(&settings).await;
        let mut sources: Vec<CatalogSource> = providers
            .iter()
            .map(|id| CatalogSource::loading(id, providers::source_name(id), false))
            .chain(
                agents
                    .iter()
                    .map(|id| CatalogSource::loading(id, agent_name(id), true)),
            )
            .filter(|source| retry.is_none_or(|retry| source.id == retry))
            .collect();
        let publish = |sources: &[CatalogSource]| {
            if let Some(updates) = updates {
                let _ = updates.send(ModelCatalog {
                    sources: sources.to_vec(),
                });
            }
        };
        publish(&sources);
        let (settings, root, preferences) = (&settings, root.as_path(), &preferences);
        let mut loads: FuturesUnordered<_> = sources
            .iter()
            .enumerate()
            .map(|(at, slot)| {
                let (id, name, agent) = (slot.id.clone(), slot.name.clone(), slot.agent);
                Box::pin(async move {
                    let load = async {
                        if agent {
                            if retry.is_some() {
                                self.refresh_agent_in(&id, settings).await;
                            }
                            self.agent_source(thread, &id, root, settings).await
                        } else {
                            let mut source = self.provider_source(id.clone(), settings).await;
                            preferences.apply(&mut source, true);
                            source
                        }
                    };
                    let source = tokio::time::timeout(timeout, load)
                        .await
                        .unwrap_or_else(|_| CatalogSource {
                            failure: Some(format!(
                                "{name} didn't list its models in {} s.",
                                timeout.as_secs()
                            )),
                            loading: false,
                            ..CatalogSource::loading(&id, name.clone(), agent)
                        });
                    (at, source)
                })
            })
            .collect();
        while let Some((at, source)) = loads.next().await {
            if let Some(slot) = sources.get_mut(at) {
                *slot = source;
            }
            publish(&sources);
        }
        Ok(ModelCatalog { sources })
    }

    /// The external agent `id` with the models it offers, or why it offers none.
    async fn agent_source(
        &self,
        thread: ThreadId,
        id: &str,
        root: &std::path::Path,
        settings: &Settings,
    ) -> CatalogSource {
        let offered = self
            .inner
            .agents
            .offered_models(thread, id, root, settings)
            .await;
        let (models, failure) = match offered {
            Ok(Some(choices)) => (
                choices
                    .into_iter()
                    .map(|choice| CatalogModel::offered(id, choice))
                    .collect(),
                None,
            ),
            Ok(None) if let Some(reason) = self.adapter_failure(id) => (Vec::new(), Some(reason)),
            Ok(None) => (
                vec![CatalogModel::new(
                    ModelSpec::new(id, agents::CONFIGURED_MODEL),
                    AGENT_CONFIGURED_MODEL.to_owned(),
                    None,
                )],
                None,
            ),
            Err(failure) => (Vec::new(), Some(failure.message)),
        };
        CatalogSource {
            models,
            failure,
            loading: false,
            ..CatalogSource::loading(id, agent_name(id), true)
        }
    }
}

/// The name of an agent: a known agent's, or the id of a declared one.
fn agent_name(id: &str) -> String {
    KNOWN_AGENTS
        .iter()
        .find(|known| known.id == id)
        .map_or_else(|| id.to_owned(), |known| known.policy.name.to_owned())
}
