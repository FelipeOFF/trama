//! The model of a native subagent (#185, L107) and the tool `list_subagent_models`.
//!
//! The model comes, in this order, from the `model` the parent asked for, when
//! `subagents.allow_parent_model_override` lets it; from the profile's `overrides.<provider>` for
//! the parent's provider; from the profile's `model`; and otherwise from the parent's model. A
//! model the parent or the profile names must be in its provider's catalog, and its effort among
//! the levels the model takes, as the reference's.

use serde::Deserialize;
use serde_json::{Value, json};
use trama_core::{Effort, ModelRef, ThreadId};
use trama_llm::{Model, ToolDefinition};

use crate::isolation::tool::IsolationAccess;
use crate::model::{ModelSpec, TurnModel};
use crate::owner::Prepared;
use crate::provider_turn::TurnSettings;
use crate::subagent_profiles::{OVERRIDE_SETTING, Profile};
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput, parse};
use crate::{Runtime, RuntimeError, Settings};

/// The name of the tool.
pub const LIST_SUBAGENT_MODELS: &str = "list_subagent_models";

/// The reference's refusal of a model the parent asked for and the provider does not list.
pub const REQUESTED_MODEL_UNAVAILABLE: &str = "the requested subagent model is unavailable";

/// The reference's refusal of the listing outside a turn that can list.
const LISTING_UNAVAILABLE: &str = "subagent model listing is unavailable in this turn";

/// Where the model of a subagent came from.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Choice {
    /// The parent's `model`.
    Requested(ModelSpec),
    /// The profile's override for the parent's provider, or its pinned model.
    Configured(ModelSpec),
    /// The parent's own model.
    Parent(ModelSpec),
}

/// Whether the parent may name the model of its subagents (`subagents.allow_parent_model_override`).
pub fn parent_may_choose(settings: &Settings) -> Result<bool, crate::SettingsError> {
    Ok(settings.get(OVERRIDE_SETTING)?.unwrap_or(true))
}

/// The model the order of L107 picks, before the catalog checks it.
fn choose(
    parent: Option<&ModelRef>,
    requested: Option<&str>,
    allowed: bool,
    profile: &Profile,
) -> Result<Choice, String> {
    if allowed && let Some(selector) = requested.map(str::trim).filter(|text| !text.is_empty()) {
        return selected(selector, parent).map(Choice::Requested);
    }
    if let Some(spec) = parent.and_then(|parent| profile.overrides.get(&parent.provider_id)) {
        return Ok(Choice::Configured(spec.clone()));
    }
    if let Some(spec) = &profile.model {
        return Ok(Choice::Configured(spec.clone()));
    }
    let parent = parent.ok_or_else(|| "the parent thread has no model yet".to_owned())?;
    Ok(Choice::Parent(ModelSpec {
        provider: parent.provider_id.clone(),
        model: parent.model_id.clone(),
        effort: parent.effort,
    }))
}

/// The model of a selector the parent wrote: `provider/model-id`, or a `model-id` of the parent's
/// provider, with an optional `[effort=<level>]`.
fn selected(selector: &str, parent: Option<&ModelRef>) -> Result<ModelSpec, String> {
    let name = selector.split('[').next().unwrap_or_default();
    let full = match parent {
        Some(parent) if !name.contains('/') => format!("{}/{selector}", parent.provider_id),
        _ => selector.to_owned(),
    };
    full.parse::<ModelSpec>()
        .map_err(|error| format!("`{selector}` is not a model selector: {error}"))
}

/// A model of the listing, with the effort levels it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct SubagentModel {
    pub spec: ModelSpec,
    pub name: String,
    pub efforts: Vec<Effort>,
    pub default_effort: Option<Effort>,
}

impl SubagentModel {
    fn for_model(&self) -> Value {
        let levels: Vec<Value> = self
            .efforts
            .iter()
            .map(|level| {
                json!({
                    "value": level.as_str(),
                    "name": effort_name(*level),
                    "is_default": self.default_effort == Some(*level),
                })
            })
            .collect();
        json!({
            "model": self.spec.to_string(),
            "name": self.name,
            "supported_effort_levels": levels,
        })
    }
}

/// The readable name of an effort level.
const fn effort_name(level: Effort) -> &'static str {
    match level {
        Effort::Minimal => "Minimal",
        Effort::Low => "Low",
        Effort::Medium => "Medium",
        Effort::High => "High",
        Effort::XHigh => "Extra high",
        Effort::Max => "Max",
    }
}

impl Runtime {
    /// The model of a subagent of `parent` with the profile: the order of L107, with a model the
    /// parent or the profile names checked against its provider's catalog.
    pub(crate) async fn subagent_model(
        &self,
        parent: ThreadId,
        requested: Option<&str>,
        profile: &Profile,
        settings: &Settings,
    ) -> Result<(ModelRef, Prepared), RuntimeError> {
        let refused = |reason: String| RuntimeError::SubagentRefused { reason };
        let latest = self
            .inner
            .db
            .run(move |db| db.thread_model_context(parent))
            .await?
            .latest_model;
        let allowed = parent_may_choose(settings)?;
        let choice = choose(latest.as_ref(), requested, allowed, profile).map_err(refused)?;
        let (spec, configured) = match choice {
            Choice::Parent(spec) | Choice::Requested(spec) => (spec, false),
            Choice::Configured(spec) => (spec, true),
        };
        if spec.provider == crate::claude_agent::PROVIDER
            || crate::agents::declared(settings, &spec.provider)?.is_some()
        {
            return Err(refused(
                "a native subthread requires a provider model".to_owned(),
            ));
        }
        let prepared = self
            .prepare_subagent_model(&spec, configured, settings)
            .await
            .map_err(refused)?;
        Ok((
            spec.model_ref(),
            Prepared::Provider(Box::new(Ok(prepared)), TurnSettings::read(settings)?),
        ))
    }

    /// Uses the same catalog entry to validate the selector and run the child's first turn.
    async fn prepare_subagent_model(
        &self,
        spec: &ModelSpec,
        configured: bool,
        settings: &Settings,
    ) -> Result<TurnModel, String> {
        let unavailable = || {
            if configured {
                format!(
                    "subagent model `{}/{}` is unavailable",
                    spec.provider, spec.model
                )
            } else {
                REQUESTED_MODEL_UNAVAILABLE.to_owned()
            }
        };
        let provider = self
            .inner
            .providers
            .build(&spec.provider, settings)
            .map_err(|_| unavailable())?;
        let model = provider
            .models()
            .await
            .map_err(|_| unavailable())?
            .into_iter()
            .find(|model| model.id == spec.model && crate::providers::chats(&model.id))
            .ok_or_else(unavailable)?;
        match spec.effort {
            Some(level) if model.efforts.is_empty() => Err(format!(
                "`{}/{}` exposes no selectable effort levels; omit `{}`",
                spec.provider,
                spec.model,
                level.as_str()
            )),
            Some(level) if !model.efforts.contains(&level) => {
                let levels: Vec<&str> = model.efforts.iter().map(|level| level.as_str()).collect();
                Err(format!(
                    "`{}` is not an effort level of `{}/{}`; it takes {}",
                    level.as_str(),
                    spec.provider,
                    spec.model,
                    levels.join(", ")
                ))
            }
            _ => Ok(TurnModel {
                provider_id: spec.provider.as_str().into(),
                provider,
                model,
                effort: spec.effort,
            }),
        }
    }

    /// The models a subagent of `parent` can run (#185): the parent's model first, then the
    /// other models of its provider, those of the parent's family first, each with the effort
    /// levels it takes.
    pub async fn subagent_models(
        &self,
        parent: ThreadId,
    ) -> Result<Vec<SubagentModel>, RuntimeError> {
        let refused = |reason: String| RuntimeError::SubagentRefused { reason };
        let context = self
            .inner
            .db
            .run(move |db| db.thread_model_context(parent))
            .await?;
        let current = context
            .latest_model
            .ok_or_else(|| refused(LISTING_UNAVAILABLE.to_owned()))?;
        let settings = self
            .inner
            .live_settings(context.workspace_root.as_deref())?;
        let models = self
            .inner
            .providers
            .chat_models(&current.provider_id, &settings)
            .await
            .map_err(|failure| refused(format!("{LISTING_UNAVAILABLE}: {failure}")))?;
        let current_entry = models
            .iter()
            .find(|model| model.id == current.model_id)
            .ok_or_else(|| refused(LISTING_UNAVAILABLE.to_owned()))?;
        let family = model_family(&current.provider_id, current_entry).map(str::to_owned);
        let mut listed: Vec<(u8, SubagentModel)> = models
            .into_iter()
            .map(|model| {
                let rank = if model.id == current.model_id {
                    0
                } else if family.is_some()
                    && model_family(&current.provider_id, &model) == family.as_deref()
                {
                    1
                } else {
                    2
                };
                let entry = SubagentModel {
                    spec: ModelSpec::new(&current.provider_id, &model.id),
                    name: model.display_name,
                    efforts: model.efforts,
                    default_effort: model.default_effort,
                };
                (rank, entry)
            })
            .collect();
        // The sort is stable: within a rank, the provider's order stays.
        listed.sort_by_key(|(rank, _)| *rank);
        Ok(listed.into_iter().map(|(_, model)| model).collect())
    }
}

fn model_family<'a>(provider: &str, model: &'a Model) -> Option<&'a str> {
    if provider == "openrouter" {
        return model.id.split_once('/').map(|(upstream, _)| upstream);
    }
    model.line.as_deref()
}

/// The tool `list_subagent_models`, offered with `spawn_subthread`.
pub struct ListSubagentModels;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {}

impl Tool for ListSubagentModels {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: LIST_SUBAGENT_MODELS.to_owned(),
            description: LIST_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, _input: &Value) -> String {
        String::new()
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(list(input, context.isolation).await) })
    }
}

async fn list(input: Value, access: Option<IsolationAccess>) -> Result<String, String> {
    let _: Input = parse(input)?;
    let access = access.ok_or_else(|| LISTING_UNAVAILABLE.to_owned())?;
    let runtime = access
        .runtime
        .as_ref()
        .and_then(crate::runtime::WeakRuntime::upgrade)
        .ok_or_else(|| LISTING_UNAVAILABLE.to_owned())?;
    match runtime.subagent_models(access.thread).await {
        Ok(models) => {
            let models: Vec<Value> = models.iter().map(SubagentModel::for_model).collect();
            Ok(json!({ "models": models }).to_string())
        }
        Err(RuntimeError::SubagentRefused { reason }) => Err(reason),
        Err(error) => Err(format!("{LISTING_UNAVAILABLE}: {error}")),
    }
}

/// The reference's description of `list_subagent_models`.
const LIST_DESCRIPTION: &str = "Lists provider-specific models available for subagent \
inference.\nCall this when the user explicitly requests a specific model and its exact identifier \
is needed, when configuring a profile, or when answering which thinking-effort levels a model \
currently supports. Do not call this to pick a model for a kind of delegated work; choose a \
`spawn_subthread` profile and omit `model` so the profile's configured model is used. Results \
list the current model first, followed by models from the same provider, with the same model \
family preferred within that provider. Each model includes the live effort values accepted by \
`spawn_subthread`, their readable names, and whether the provider marks each level as its \
default. An empty effort list means the model exposes no selectable supported effort levels.";

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::*;
    use crate::subagent_profiles::Profiles;

    fn parent() -> ModelRef {
        ModelRef {
            provider_id: "anthropic".to_owned(),
            model_id: "claude-opus-5-5".to_owned(),
            effort: Some(Effort::High),
        }
    }

    fn worker() -> Profile {
        Profiles::default().get(None).unwrap().clone()
    }

    #[test]
    fn the_requested_model_comes_first_unless_the_setting_forbids_it() {
        let mut profile = worker();
        profile.model = Some(ModelSpec::new("openai", "gpt-6"));
        let parent = parent();

        assert_eq!(
            choose(
                Some(&parent),
                Some("claude-haiku-4-5[effort=low]"),
                true,
                &profile
            ),
            Ok(Choice::Requested(ModelSpec {
                effort: Some(Effort::Low),
                ..ModelSpec::new("anthropic", "claude-haiku-4-5")
            }))
        );
        assert_eq!(
            choose(Some(&parent), Some("claude-haiku-4-5"), false, &profile),
            Ok(Choice::Configured(ModelSpec::new("openai", "gpt-6")))
        );
    }

    #[test]
    fn the_override_of_the_parents_provider_comes_before_the_pinned_model_then_the_parent() {
        let mut profile = worker();
        profile.model = Some(ModelSpec::new("openai", "gpt-6"));
        profile.overrides = BTreeMap::from([(
            "anthropic".to_owned(),
            ModelSpec::new("anthropic", "claude-sonnet-5"),
        )]);
        let parent = parent();

        assert_eq!(
            choose(Some(&parent), None, true, &profile),
            Ok(Choice::Configured(ModelSpec::new(
                "anthropic",
                "claude-sonnet-5"
            )))
        );
        profile.overrides.clear();
        assert_eq!(
            choose(Some(&parent), None, true, &profile),
            Ok(Choice::Configured(ModelSpec::new("openai", "gpt-6")))
        );
        profile.model = None;
        assert_eq!(
            choose(Some(&parent), None, true, &profile),
            Ok(Choice::Parent(ModelSpec {
                effort: Some(Effort::High),
                ..ModelSpec::new("anthropic", "claude-opus-5-5")
            }))
        );
        assert!(choose(None, None, true, &profile).is_err());
    }

    #[test]
    fn a_selector_that_is_not_one_is_refused_with_it() {
        let refused = choose(Some(&parent()), Some("x[effort=huge]"), true, &worker()).unwrap_err();
        assert!(refused.contains("`x[effort=huge]`"), "{refused}");
    }

    #[test]
    fn openrouter_groups_models_by_upstream_provider() {
        let current = Model::new("anthropic/claude-opus-5.5");
        let same_upstream = Model::new("anthropic/claude-sonnet-5");
        let other_upstream = Model::new("openai/gpt-6");

        assert_eq!(model_family("openrouter", &current), Some("anthropic"));
        assert_eq!(
            model_family("openrouter", &same_upstream),
            Some("anthropic")
        );
        assert_eq!(model_family("openrouter", &other_upstream), Some("openai"));
    }
}
