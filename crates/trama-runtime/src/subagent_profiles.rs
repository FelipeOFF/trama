//! The profiles of the native subagents (#185, L103, L106), as the reference's.
//!
//! Three profiles are built in: `worker`, the default, with every tool, and `scout` and
//! `reviewer`, with the terminal and the web but without the editing tools. The scout works in
//! the parent's live checkout (`shared`) and cannot delegate; the others get an isolated copy and
//! can start children of their own. `subagents.profiles.<id>` adjusts a built-in or adds a profile
//! of the person's, which has the worker's tools. A child keeps the tools and the checkout of the
//! profile it was started with, so the cache prefix of its thread does not change (L112).

use std::collections::BTreeMap;
use std::fmt::Write as _;

use serde::Deserialize;
use serde_json::Value;
use trama_core::Effort;

use crate::model::ModelSpec;
use crate::{Settings, SettingsError};

/// The setting with the person's profiles and the adjustments of the built-ins.
pub const PROFILES_SETTING: &str = "subagents.profiles";

/// The setting that lets the parent ask for a model other than the profile's (L107).
pub const OVERRIDE_SETTING: &str = "subagents.allow_parent_model_override";

/// The profile a subthread starts with when the parent names none.
pub const WORKER: &str = "worker";

/// The built-in profile that gathers information in the parent's live checkout.
pub const SCOUT: &str = "scout";

/// The built-in profile that verifies work already in the checkout.
pub const REVIEWER: &str = "reviewer";

/// How many profiles can be active, counting the three built-ins, as the reference's.
pub const MAX_PROFILES: usize = 10;

const MAX_NAME_BYTES: usize = 64;
const MAX_DESCRIPTION_BYTES: usize = 1_000;
const MAX_PROMPT_BYTES: usize = 64 * 1024;

/// The built-ins: id, name, description, the reference's, and checkout.
const BUILT_INS: [(&str, &str, &str, ProfileCheckout); 3] = [
    (
        WORKER,
        "Worker",
        "Implements the changes the parent specifies, with full tool access.",
        ProfileCheckout::Isolated,
    ),
    (
        SCOUT,
        "Scout",
        "Finds information in the worktrees or on the web and reports back; has terminal and web \
         access but no file-editing tools.",
        ProfileCheckout::Shared,
    ),
    (
        REVIEWER,
        "Reviewer",
        "Verifies work already present in the worktrees, regardless of who did it, and reports \
         problems; has terminal and web access but no file-editing tools.",
        ProfileCheckout::Isolated,
    ),
];

/// The tools a profile without editing leaves out: the editing tools, the settings tool and the
/// merge of a child's copy, as the reference's editing group.
pub const EDITING_TOOLS: [&str; 4] = [
    trama_tools::edit_file::NAME,
    trama_tools::apply_patch::NAME,
    crate::tools::trama_settings::NAME,
    crate::isolation::tool::NAME,
];

/// Whether a child of this profile gets the editing tools: all but the scout and the reviewer.
pub fn edits(profile: &str) -> bool {
    !matches!(profile, SCOUT | REVIEWER)
}

/// Whether a child of this profile can start children of its own: all but the scout.
pub fn spawns(profile: &str) -> bool {
    profile != SCOUT
}

/// Where a child of the profile works.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProfileCheckout {
    /// Its own isolated copy of the parent's checkout, merged back only by `merge_checkout`.
    #[default]
    Isolated,
    /// The parent's live checkout.
    Shared,
}

/// A profile a subthread can start with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Profile {
    pub id: String,
    /// The name to show.
    pub name: String,
    /// When to delegate to it.
    pub description: String,
    pub checkout: ProfileCheckout,
    /// The instructions after the base prompt of the child.
    pub prompt: Option<String>,
    /// The model it is pinned to, with the `thinking` as its effort.
    pub model: Option<ModelSpec>,
    /// The model it runs when the parent runs on the keyed provider, before [`Profile::model`].
    pub overrides: BTreeMap<String, ModelSpec>,
}

impl Profile {
    fn built_in((id, name, description, checkout): (&str, &str, &str, ProfileCheckout)) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            description: description.to_owned(),
            checkout,
            prompt: None,
            model: None,
            overrides: BTreeMap::new(),
        }
    }

    /// Whether a child of it works in the parent's live checkout.
    pub fn shared(&self) -> bool {
        self.checkout == ProfileCheckout::Shared
    }
}

/// The active profiles: the built-ins, then the person's, by id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profiles(Vec<Profile>);

impl Default for Profiles {
    fn default() -> Self {
        Self(BUILT_INS.into_iter().map(Profile::built_in).collect())
    }
}

/// A profile as the settings write it.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    checkout: Option<ProfileCheckout>,
    #[serde(default)]
    prompt: Option<String>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    #[serde(default)]
    overrides: BTreeMap<String, OverrideEntry>,
}

/// The model of a profile for one provider of the parent.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverrideEntry {
    model: String,
    #[serde(default)]
    thinking: Option<String>,
}

/// How a field of a profile that does not hold is refused, by the path of the field.
type Refusal<'a> = &'a dyn Fn(&[&str], String) -> SettingsError;

impl Entry {
    /// Puts the fields the entry sets on the profile, refusing one that does not hold with the
    /// path of its field.
    fn apply(self, profile: &mut Profile, at: Refusal<'_>) -> Result<(), SettingsError> {
        let field = |name: &'static str| move |message: String| at(&[name], message);
        if let Some(name) = self.name {
            display_name(&name).map_err(field("name"))?;
            profile.name = name;
        }
        if let Some(description) = self.description {
            bounded(&description, MAX_DESCRIPTION_BYTES).map_err(field("description"))?;
            profile.description = description;
        }
        if let Some(checkout) = self.checkout {
            profile.checkout = checkout;
        }
        if let Some(prompt) = self.prompt {
            bounded(&prompt, MAX_PROMPT_BYTES).map_err(field("prompt"))?;
            profile.prompt = Some(prompt);
        }
        if let Some(model) = pinned_with(self.model.as_deref(), self.thinking.as_deref(), at)? {
            profile.model = Some(model);
        }
        for (provider, choice) in self.overrides {
            let spec = choice
                .spec(&provider)
                .map_err(|message| at(&["overrides", &provider], message))?;
            profile.overrides.insert(provider, spec);
        }
        Ok(())
    }
}

impl OverrideEntry {
    /// The model of the keyed provider, with its effort.
    fn spec(&self, provider: &str) -> Result<ModelSpec, String> {
        let model = self.model.trim();
        if model.is_empty() || model.contains(['[', ']']) {
            return Err("`model` must be a model id of the keyed provider".to_owned());
        }
        let mut spec = ModelSpec::new(provider, model);
        spec.effort = self.thinking.as_deref().map(effort).transpose()?;
        Ok(spec)
    }
}

/// The pinned model of a profile with the effort of its `thinking`, which requires the model.
fn pinned_with(
    model: Option<&str>,
    thinking: Option<&str>,
    at: Refusal<'_>,
) -> Result<Option<ModelSpec>, SettingsError> {
    let thinking = thinking
        .map(effort)
        .transpose()
        .map_err(|message| at(&["thinking"], message))?;
    let Some(model) = model else {
        return match thinking {
            Some(_) => Err(at(
                &["thinking"],
                "`thinking` requires a `model`".to_owned(),
            )),
            None => Ok(None),
        };
    };
    let mut spec = pinned(model).map_err(|message| at(&["model"], message))?;
    spec.effort = thinking;
    Ok(Some(spec))
}

/// A name to show: one line, not blank, within the limit.
fn display_name(name: &str) -> Result<(), String> {
    bounded(name, MAX_NAME_BYTES)?;
    if name.chars().any(char::is_control) {
        return Err("`name` must be a single line without control characters".to_owned());
    }
    Ok(())
}

impl Profiles {
    /// The profiles of the settings, the built-ins adjusted by theirs; a profile that does not
    /// hold refuses them all, with its key and the file that defines it.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        let mut profiles = Self::default();
        let Some(entries) = settings.get::<BTreeMap<String, Value>>(PROFILES_SETTING)? else {
            return Ok(profiles);
        };
        let invalid = |path: &[&str], message: String| {
            let mut full = vec!["subagents", "profiles"];
            full.extend_from_slice(path);
            SettingsError::invalid(&full.join("."), settings.origin(&full), message)
        };
        for (id, value) in entries {
            if let Err(message) = valid_id(&id) {
                return Err(invalid(&[], message));
            }
            let entry: Entry = serde_json::from_value(value)
                .map_err(|error| invalid(&[&id], error.to_string()))?;
            let at = |field: &[&str], message: String| {
                let mut path = vec![id.as_str()];
                path.extend_from_slice(field);
                invalid(&path, message)
            };
            if let Some(index) = profiles.0.iter().position(|profile| profile.id == id) {
                entry.apply(&mut profiles.0[index], &at)?;
                continue;
            }
            if entry
                .description
                .as_deref()
                .is_none_or(|text| text.trim().is_empty())
            {
                return Err(at(
                    &[],
                    format!("custom profile `{id}` needs a `description`"),
                ));
            }
            let mut profile = Profile {
                name: id.clone(),
                ..Profile::built_in((&id, "", "", ProfileCheckout::Isolated))
            };
            entry.apply(&mut profile, &at)?;
            profiles.0.push(profile);
        }
        if profiles.0.len() > MAX_PROFILES {
            return Err(invalid(
                &[],
                format!(
                    "at most {MAX_PROFILES} profiles are allowed, including the three built-ins"
                ),
            ));
        }
        Ok(profiles)
    }

    /// The profile the parent named, `worker` when it named none.
    pub fn get(&self, named: Option<&str>) -> Result<&Profile, String> {
        let id = named
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .unwrap_or(WORKER);
        self.0
            .iter()
            .find(|profile| profile.id == id)
            .ok_or_else(|| {
                let available: Vec<&str> =
                    self.0.iter().map(|profile| profile.id.as_str()).collect();
                format!(
                    "unknown agent profile `{id}`; available profiles: {}",
                    available.join(", ")
                )
            })
    }

    /// The profiles, the built-ins first.
    pub fn all(&self) -> &[Profile] {
        &self.0
    }

    /// What the `profile` parameter of `spawn_subthread` lists: each id with when to use it.
    pub fn catalog(&self) -> String {
        let mut text = String::from("Available profiles:");
        for profile in &self.0 {
            let checkout = match profile.checkout {
                ProfileCheckout::Isolated => "isolated",
                ProfileCheckout::Shared => "shared",
            };
            let _ = write!(
                text,
                "\n- `{}` ({checkout}): {}",
                profile.id,
                profile.description.trim()
            );
        }
        text
    }
}

/// Refuses an id that is not one, with the reference's text.
fn valid_id(id: &str) -> Result<(), String> {
    let Some(first) = id.chars().next() else {
        return Err("profile ids must not be empty".to_owned());
    };
    let allowed = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '-' | '_');
    if !(first.is_ascii_lowercase() || first.is_ascii_digit()) || !id.chars().all(allowed) {
        return Err(format!(
            "invalid profile id `{id}`: profile ids may only contain lowercase ASCII letters, \
             digits, `-`, and `_`, and must start with a letter or digit"
        ));
    }
    Ok(())
}

/// A text field that is not blank and fits in `limit` UTF-8 bytes.
fn bounded(text: &str, limit: usize) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err("the value must not be blank".to_owned());
    }
    if text.len() > limit {
        return Err(format!("the value must be at most {limit} UTF-8 bytes"));
    }
    Ok(())
}

/// The effort level of a `thinking`.
fn effort(text: &str) -> Result<Effort, String> {
    text.trim()
        .parse()
        .map_err(|_| format!("`{text}` is not an effort level"))
}

/// The pinned model of a profile, `provider/model-id`, with the effort in `thinking`.
fn pinned(text: &str) -> Result<ModelSpec, String> {
    let malformed = || {
        "`model` must name the provider as `provider/model-id`, for example \
         `anthropic/claude-opus-5-5`"
            .to_owned()
    };
    let spec: ModelSpec = text.trim().parse().map_err(|_| malformed())?;
    if spec.effort.is_some() {
        return Err("put the effort of `model` in `thinking`".to_owned());
    }
    Ok(spec)
}
