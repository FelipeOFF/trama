//! The catalog of the composer bar's model selector (#151): one list with the models of the
//! providers and of the external agents, as the reference's picker groups them ("Models",
//! "Claude Agent (ACP)", "Other Agents"). Choosing one is asking for it in the next prompt.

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
    added: Vec<PickerModel>,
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

    /// The two lists; a list that cannot be read counts as empty, with a warning in the log.
    fn read(settings: &Settings) -> Self {
        Self {
            added: Self::list(settings, "model_picker.custom_models"),
            hidden: Self::list(settings, "model_picker.hidden_models"),
        }
    }

    /// Adds the source's additional models after its catalog's, once, and takes the hidden ones
    /// out when `hide` asks.
    fn apply(&self, source: &mut CatalogSource, hide: bool) {
        for added in self
            .added
            .iter()
            .filter(|added| added.provider_id == source.id)
        {
            if !source
                .models
                .iter()
                .any(|model| model.spec.model == added.model_id)
            {
                source.models.push(CatalogModel::new(
                    ModelSpec::new(&source.id, &added.model_id),
                    added.model_id.clone(),
                    None,
                ));
            }
        }
        if hide {
            source.models.retain(|model| {
                !self.hidden.iter().any(|hidden| {
                    hidden.provider_id == model.spec.provider && hidden.model_id == model.spec.model
                })
            });
        }
    }
}

/// The minimal metadata for an additional model that its provider did not list.
pub fn additional_model(settings: &Settings, spec: &ModelSpec) -> Option<trama_llm::Model> {
    PickerModels::list(settings, "model_picker.custom_models")
        .iter()
        .any(|entry| entry.provider_id == spec.provider && entry.model_id == spec.model)
        .then(|| trama_llm::Model::new(&spec.model))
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
    /// Why its models could not be listed, as a catalog that failed or an agent that did not
    /// start.
    pub failure: Option<String>,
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
        self.read_model_catalog(thread, None).await
    }

    /// Retries a source in the settings of the thread that lists it.
    pub async fn retry_model_catalog(
        &self,
        thread: ThreadId,
        source: &str,
    ) -> Result<ModelCatalog, RuntimeError> {
        self.read_model_catalog(thread, Some(source)).await
    }

    /// The providers' sources of the instance's settings with every model, the hidden ones too,
    /// and no agent: what Settings › LLM Providers lists in "Models Shown in Picker" (#228).
    pub async fn provider_catalog(&self) -> Result<ModelCatalog, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        Ok(ModelCatalog {
            sources: self.provider_sources(&settings, false).await,
        })
    }

    /// The sources of the providers, with their "Additional Models" (`model_picker.custom_models`)
    /// after the catalog's and, when `hide` asks, without the models "Models Shown in Picker"
    /// hides (`model_picker.hidden_models`).
    async fn provider_sources(&self, settings: &Settings, hide: bool) -> Vec<CatalogSource> {
        let preferences = PickerModels::read(settings);
        let mut sources = Vec::new();
        for id in self.inner.providers.listed(settings).await {
            let models = self.inner.providers.chat_models(&id, settings).await;
            let name = providers::source_name(&id);
            let mut source = match models {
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
                },
                Err(failure) => CatalogSource {
                    id,
                    name,
                    agent: false,
                    models: Vec::new(),
                    failure: Some(failure),
                },
            };
            preferences.apply(&mut source, hide);
            sources.push(source);
        }
        // The reference's order of the sources (L183): the subscriptions before the keys, each in
        // the order of the built-in providers, then the custom ones and the local servers. The
        // default model keeps its own order (H17).
        sources.sort_by_key(|source| !providers::is_subscription(&source.id));
        sources
    }

    async fn read_model_catalog(
        &self,
        thread: ThreadId,
        retry: Option<&str>,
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
        if let Some(source) = retry {
            self.refresh_agent_in(source, &settings).await;
        }
        let mut sources = self.provider_sources(&settings, true).await;
        let known = KNOWN_AGENTS.iter().map(|agent| agent.id.to_owned());
        let declared = agents::ids(&settings)
            .into_iter()
            .filter(|id| matches!(agents::declared(&settings, id), Ok(Some(_))));
        let enabled: Vec<String> = known
            .chain(declared)
            .filter(|id| crate::known_agents::enabled(&settings, id))
            .collect();
        for id in enabled {
            let offered = self
                .inner
                .agents
                .offered_models(thread, &id, &root, &settings)
                .await;
            let (models, failure) = match offered {
                Ok(Some(choices)) => (
                    choices
                        .into_iter()
                        .map(|choice| CatalogModel::offered(&id, choice))
                        .collect(),
                    None,
                ),
                Ok(None) if let Some(reason) = self.adapter_failure(&id) => {
                    (Vec::new(), Some(reason))
                }
                Ok(None) => (
                    vec![CatalogModel::new(
                        ModelSpec::new(&id, agents::CONFIGURED_MODEL),
                        AGENT_CONFIGURED_MODEL.to_owned(),
                        None,
                    )],
                    None,
                ),
                Err(failure) => (Vec::new(), Some(failure.message)),
            };
            let name = KNOWN_AGENTS
                .iter()
                .find(|known| known.id == id)
                .map_or_else(|| id.clone(), |known| known.policy.name.to_owned());
            sources.push(CatalogSource {
                id,
                name,
                agent: true,
                models,
                failure,
            });
        }
        Ok(ModelCatalog { sources })
    }
}
