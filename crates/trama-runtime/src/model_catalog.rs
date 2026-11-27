//! The catalog of the composer bar's model selector (#151): one list with the models of the
//! providers and of the external agents, as the reference's picker groups them ("Models",
//! "Claude Agent (ACP)", "Other Agents"). Choosing one is asking for it in the next prompt.

use trama_core::ThreadId;

use crate::{CLAUDE_AGENT, ModelSpec, Runtime, RuntimeError, agents};

/// The reference's name of an agent's own model, when the agent offers no choice.
pub const AGENT_CONFIGURED_MODEL: &str = "Agent-configured model";

/// The model an external agent runs without a choice: the Claude Agent's `default`.
const AGENT_DEFAULT: &str = "default";

/// The models of the providers and of the external agents the thread can switch to.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ModelCatalog {
    /// The providers, then the Claude Agent, then the declared agents.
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
}

impl Runtime {
    /// The models the thread can switch to (#151): the conversing models of the providers with a
    /// credential and of the custom providers, and the models each external agent offers.
    pub async fn model_catalog(&self, thread: ThreadId) -> Result<ModelCatalog, RuntimeError> {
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
        let mut sources = Vec::new();
        for id in self.inner.providers.listed(&settings).await {
            let source = match self.inner.providers.chat_models(&id, &settings).await? {
                Ok(models) => CatalogSource {
                    models: models
                        .into_iter()
                        .map(|model| CatalogModel {
                            spec: ModelSpec::new(&id, &model.id),
                            name: model.display_name,
                            context_window: model.context_window,
                        })
                        .collect(),
                    id,
                    agent: false,
                    failure: None,
                },
                Err(failure) => CatalogSource {
                    id,
                    agent: false,
                    models: Vec::new(),
                    failure: Some(failure.message),
                },
            };
            sources.push(source);
        }
        let declared = settings
            .keys(agents::SECTION)
            .into_iter()
            .filter(|id| matches!(agents::declared(&settings, id), Ok(Some(_))));
        for id in std::iter::once(CLAUDE_AGENT.to_owned()).chain(declared) {
            let offered = self
                .inner
                .agents
                .offered_models(&id, &root, &settings)
                .await;
            let (models, failure) = match offered {
                Ok(Some(choices)) => (
                    choices
                        .into_iter()
                        .map(|choice| CatalogModel {
                            spec: ModelSpec::new(&id, &choice.value),
                            name: choice.name,
                            context_window: None,
                        })
                        .collect(),
                    None,
                ),
                Ok(None) => (
                    vec![CatalogModel {
                        spec: ModelSpec::new(&id, AGENT_DEFAULT),
                        name: AGENT_CONFIGURED_MODEL.to_owned(),
                        context_window: None,
                    }],
                    None,
                ),
                Err(failure) => (Vec::new(), Some(failure.message)),
            };
            sources.push(CatalogSource {
                id,
                agent: true,
                models,
                failure,
            });
        }
        Ok(ModelCatalog { sources })
    }
}
