//! The agents the Trama knows by itself (L141): the Claude Agent, Codex, the Gemini CLI,
//! Antigravity and Kimi Code, in the order the model selector lists them, each with the policy of
//! its adapter in the ACP registry (`trama_acp::install::allowlist`).
//!
//! Each one starts off and turns on with its switch, `agents.<id>.enabled`, which the selector
//! reads every time it opens (L143). A known agent needs no declaration: the Trama installs its
//! adapter from the registry the first time it runs. A `command` in `agents.<id>` declares the
//! agent instead, with the person's own command, as any other declared agent.

use std::collections::HashMap;
use std::sync::PoisonError;

use serde_json::{Map, Value};
use trama_acp::AuthState;
use trama_acp::install::Policy;
use trama_acp::install::allowlist;
use trama_db::ENABLE_AGENTS_WITH_THREADS;

use crate::agents::{self, Entry};
use crate::instance_events::InstanceEvent;
use crate::{Runtime, RuntimeError, Settings, claude_agent};

/// An agent the Trama knows by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownAgent {
    /// The id in the settings and in the model, as `codex/<model>`.
    pub id: &'static str,
    /// The policy of its adapter in the registry, with its name.
    pub policy: Policy,
}

/// The known agents, in the selector's order.
pub const KNOWN_AGENTS: [KnownAgent; 5] = [
    KnownAgent {
        id: claude_agent::PROVIDER,
        policy: allowlist::CLAUDE_AGENT,
    },
    KnownAgent {
        id: "codex",
        policy: allowlist::CODEX,
    },
    KnownAgent {
        id: "gemini",
        policy: allowlist::GEMINI,
    },
    KnownAgent {
        id: "antigravity",
        policy: allowlist::ANTIGRAVITY,
    },
    KnownAgent {
        id: "kimi-code",
        policy: allowlist::KIMI_CODE,
    },
];

/// The known agent with this id.
pub fn known(id: &str) -> Option<&'static KnownAgent> {
    KNOWN_AGENTS.iter().find(|agent| agent.id == id)
}

/// Whether the agent `id` is on: its switch, `agents.<id>.enabled`, or, without one, off for a
/// known agent and on for a declared one. An entry that cannot be read is off.
pub fn enabled(settings: &Settings, id: &str) -> bool {
    let entry = settings
        .get_at::<Entry>(&[agents::SECTION, id])
        .ok()
        .flatten()
        .unwrap_or_default();
    entry.enabled.unwrap_or_else(|| entry.command.is_some())
}

/// How far the adapter of an agent got in this run of the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum AdapterState {
    /// Not looked at yet.
    Unchecked,
    /// Being installed from the registry for the first time.
    Installing,
    /// Being checked against the registry, and installed again when it lists a newer version.
    Updating,
    /// Installed, with its version; none for the Claude Agent of `TRAMA_CLAUDE_ACP_EXECUTABLE`.
    Installed { version: Option<String> },
    /// Not installed or not updated, with why, and the version still installed, if one is.
    Failed {
        reason: String,
        installed: Option<String>,
    },
    /// A declared agent, whose command the Trama does not install.
    Declared,
}

/// What the agent said of its login (`auth/status`) in this run of the runtime.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum LoginState {
    /// Not asked yet.
    Unchecked,
    /// Being asked: the agent is starting or has not answered.
    Checking,
    /// The agent has a login, which does not promise it is still valid.
    SignedIn,
    /// The person has to sign in to the agent.
    SignedOut,
    /// The agent needs no login.
    NotRequired,
    /// The agent could not tell.
    Unknown,
    /// The agent did not start or did not answer, with why.
    Failed { reason: String },
}

/// The state of an agent, for the selector, the onboarding and Settings › LLM Providers.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AgentState {
    /// The id in the settings and in the model.
    pub id: String,
    /// The name to show: the registry's name of a known agent, the id of a declared one.
    pub name: String,
    /// Whether its switch is on (`agents.<id>.enabled`).
    pub enabled: bool,
    pub adapter: AdapterState,
    pub login: LoginState,
}

/// The adapter and login states of the agents, as the runtime last saw them.
#[derive(Debug, Default)]
pub struct AgentStates {
    states: std::sync::Mutex<HashMap<String, (AdapterState, LoginState)>>,
}

impl AgentStates {
    fn get(&self, id: &str) -> (AdapterState, LoginState) {
        self.lock()
            .get(id)
            .cloned()
            .unwrap_or((AdapterState::Unchecked, LoginState::Unchecked))
    }

    fn set_adapter(&self, id: &str, adapter: AdapterState) {
        self.lock()
            .entry(id.to_owned())
            .or_insert((AdapterState::Unchecked, LoginState::Unchecked))
            .0 = adapter;
    }

    fn set_login(&self, id: &str, login: LoginState) {
        self.lock()
            .entry(id.to_owned())
            .or_insert((AdapterState::Unchecked, LoginState::Unchecked))
            .1 = login;
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, (AdapterState, LoginState)>> {
        self.states.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Runtime {
    /// The state of every agent (#212): the known ones, in the selector's order, then the
    /// declared ones, each with its switch from the instance's settings and its adapter and login
    /// as the runtime last saw them. [`InstanceEvent::AgentsChanged`] tells when they change.
    pub fn agent_states(&self) -> Result<Vec<AgentState>, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        let declared: Vec<String> = settings
            .keys(agents::SECTION)
            .into_iter()
            .filter(|id| matches!(agents::declared(&settings, id), Ok(Some(_))))
            .collect();
        let known = KNOWN_AGENTS
            .iter()
            .filter(|agent| !declared.iter().any(|id| id == agent.id))
            .map(|agent| (agent.id.to_owned(), agent.policy.name.to_owned()));
        let declared = declared.iter().map(|id| (id.clone(), id.clone()));
        Ok(known
            .chain(declared)
            .map(|(id, name)| {
                let (adapter, login) = self.inner.agent_states.get(&id);
                let adapter = if known_agent(&settings, &id) {
                    adapter
                } else {
                    AdapterState::Declared
                };
                AgentState {
                    enabled: enabled(&settings, &id),
                    id,
                    name,
                    adapter,
                    login,
                }
            })
            .collect())
    }

    /// What the app does with the agents when it opens (L142), in the background: for each known
    /// agent that is on, installs its adapter from the registry, or updates it, and asks its
    /// login (`auth/status`), and loads the catalogs of the providers with a credential, all at
    /// once. A failure goes to the agent's state.
    pub async fn detect_agents(&self) {
        let settings = match self.inner.live_settings(None) {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "the agents were not detected: the settings could not be read");
                return;
            }
        };
        let mut checks = tokio::task::JoinSet::new();
        let runtime = self.clone();
        let catalogs = settings.clone();
        checks.spawn(async move { runtime.inner.providers.load_catalogs(&catalogs).await });
        for agent in KNOWN_AGENTS
            .iter()
            .filter(|agent| known_agent(&settings, agent.id) && enabled(&settings, agent.id))
        {
            let runtime = self.clone();
            checks.spawn(async move { runtime.check_agent(agent).await });
        }
        while checks.join_next().await.is_some() {}
    }

    /// Installs or updates the adapter of the known agent and asks its login, in a process of its
    /// own that ends right after.
    async fn check_agent(&self, agent: &KnownAgent) {
        let states = &self.inner.agent_states;
        let installation = self.update_adapter(agent).await;
        let Some(installation) = installation else {
            return;
        };
        states.set_login(agent.id, LoginState::Checking);
        self.agents_changed();
        let login = match installation.start().await {
            Ok(started) => match started.auth_status().await {
                Ok(status) => login_state(status.state),
                Err(error) => login_failure(agent, &error),
            },
            Err(error) => login_failure(agent, &error),
        };
        states.set_login(agent.id, login);
        self.agents_changed();
    }

    /// The adapter of the known agent, installed now or updated from the registry, with the state
    /// on the way; none when there is no adapter to start.
    async fn update_adapter(&self, agent: &KnownAgent) -> Option<trama_acp::install::Installation> {
        let states = &self.inner.agent_states;
        let agents = &self.inner.agents;
        let environment = match agents.environment().await {
            Ok(environment) => environment,
            Err(failure) => {
                states.set_adapter(agent.id, failed(failure.message, None));
                self.agents_changed();
                return None;
            }
        };
        if agent.id == claude_agent::PROVIDER
            && let Some(path) =
                (agents.env())(trama_acp::EXECUTABLE_ENV).filter(|path| !path.is_empty())
        {
            let installation = trama_acp::install::Installation::from_override(path.as_ref());
            let (adapter, installation) = match installation {
                Ok(installation) => (
                    AdapterState::Installed { version: None },
                    Some(installation.environment(environment)),
                ),
                Err(error) => (failed(error.to_string(), None), None),
            };
            states.set_adapter(agent.id, adapter);
            self.agents_changed();
            return installation;
        }
        let installer = agents.installer(agent).environment(environment);
        let current = installer.current();
        let installed = current
            .as_ref()
            .and_then(|current| current.version().map(str::to_owned));
        let working = if current.is_some() {
            AdapterState::Updating
        } else {
            AdapterState::Installing
        };
        states.set_adapter(agent.id, working);
        self.agents_changed();
        let outcome = match current {
            Some(current) => installer
                .update()
                .await
                .map(|update| update.map_or(current, |update| update.current().clone())),
            None => installer.install().await,
        };
        let (adapter, installation) = match outcome {
            Ok(installation) => (
                AdapterState::Installed {
                    version: installation.version().map(str::to_owned),
                },
                Some(installation),
            ),
            Err(error) => {
                tracing::warn!(agent = agent.id, %error, "the agent's adapter was not installed or updated");
                let kept = installer.current();
                (failed(error.to_string(), installed), kept)
            }
        };
        states.set_adapter(agent.id, adapter);
        self.agents_changed();
        installation
    }

    /// Turns on, once, the known agents that already have threads (L143): the first time the app
    /// opens with the agents' switch, each one whose `agents.<id>.enabled` the instance's settings
    /// do not set gets `true` there. Later calls do nothing.
    pub async fn enable_agents_with_threads(&self) -> Result<(), RuntimeError> {
        let providers = self
            .inner
            .db
            .run(|db| {
                if !db.settings_migration_pending(ENABLE_AGENTS_WITH_THREADS)? {
                    return Ok(None);
                }
                Ok(Some(db.turn_providers()?))
            })
            .await?;
        let Some(providers) = providers else {
            return Ok(());
        };
        let ids: Vec<&'static str> = providers
            .iter()
            .filter_map(|provider| known(provider))
            .map(|agent| agent.id)
            .collect();
        if !ids.is_empty() {
            let path = self.inner.instance.settings();
            let saved = tokio::task::spawn_blocking(move || {
                crate::tools::settings_file::edit(&path, |values| turn_on(values, &ids))
            })
            .await
            .unwrap_or_else(|error| std::panic::resume_unwind(error.into_panic()));
            saved.map_err(|reason| RuntimeError::SettingsNotSaved { reason })?;
        }
        self.inner
            .db
            .run(|db| db.finish_settings_migration(ENABLE_AGENTS_WITH_THREADS))
            .await
    }

    /// Why the adapter of the known agent `id` is not installed, when the startup check failed
    /// to install it.
    pub(crate) fn adapter_failure(&self, id: &str) -> Option<String> {
        match self.inner.agent_states.get(id).0 {
            AdapterState::Failed {
                reason,
                installed: None,
            } => Some(reason),
            _ => None,
        }
    }

    fn agents_changed(&self) {
        self.inner.events.send(InstanceEvent::AgentsChanged);
    }
}

/// Sets `agents.<id>.enabled` to `true` for each id whose entry does not set it.
fn turn_on(values: &mut Map<String, Value>, ids: &[&str]) {
    let section = values
        .entry(agents::SECTION)
        .or_insert_with(|| Value::Object(Map::new()));
    let Value::Object(section) = section else {
        return;
    };
    for id in ids {
        let entry = section
            .entry((*id).to_owned())
            .or_insert_with(|| Value::Object(Map::new()));
        if let Value::Object(entry) = entry
            && !entry.contains_key("enabled")
        {
            entry.insert("enabled".to_owned(), Value::Bool(true));
        }
    }
}

/// Whether `id` runs as a known agent: known and not declared with a command of the person's.
fn known_agent(settings: &Settings, id: &str) -> bool {
    known(id).is_some() && !matches!(agents::declared(settings, id), Ok(Some(_)))
}

const fn failed(reason: String, installed: Option<String>) -> AdapterState {
    AdapterState::Failed { reason, installed }
}

const fn login_state(state: AuthState) -> LoginState {
    match state {
        AuthState::Authenticated => LoginState::SignedIn,
        AuthState::Unauthenticated => LoginState::SignedOut,
        AuthState::NotRequired => LoginState::NotRequired,
        AuthState::Unknown => LoginState::Unknown,
    }
}

fn login_failure(agent: &KnownAgent, error: &trama_acp::Error) -> LoginState {
    match error {
        trama_acp::Error::Authentication { .. } => LoginState::SignedOut,
        _ => LoginState::Failed {
            reason: agents::failure(agent.id, error).message,
        },
    }
}
