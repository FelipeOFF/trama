//! The agents the Trama knows by itself (L141, L180): the Claude Agent, Codex, the Gemini CLI,
//! Antigravity, Kimi Code and Grok Build, in the order the model selector lists them, each with the policy of
//! its adapter in the ACP registry (`trama_acp::install::allowlist`).
//!
//! Each one starts off and turns on with its switch, `agents.<id>.enabled`, which the selector
//! reads every time it opens (L143). A known agent needs no declaration: the Trama installs its
//! adapter from the registry the first time it runs. Its id is the registry's (L175), and neither a
//! provider nor a declared agent can take it: the settings refuse the conflict.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::time::Instant;

use serde_json::{Map, Value};
use trama_acp::install::allowlist;
use trama_acp::install::{Installation, Installer, Policy, Update};
use trama_acp::{Agent, AuthState, Error};
use trama_db::{ENABLE_AGENTS_WITH_THREADS, ENABLE_GROK_BUILD_WITH_THREADS};

use crate::agents::{self, Declaration, Entry};
use crate::instance_events::InstanceEvent;
use crate::{Runtime, RuntimeError, Settings, SettingsError, claude_agent, providers};

/// An agent the Trama knows by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KnownAgent {
    /// The id in the settings and in the model, as `codex-acp/<model>`: the registry's id, as the
    /// reference keeps the switch (L175), but `claude-agent`, which the Trama had before.
    pub id: &'static str,
    /// The policy of its adapter in the registry, with its name.
    pub policy: Policy,
}

/// The known agents, in the selector's order.
pub const KNOWN_AGENTS: [KnownAgent; 6] = [
    KnownAgent {
        id: claude_agent::PROVIDER,
        policy: allowlist::CLAUDE_AGENT,
    },
    KnownAgent {
        id: "codex-acp",
        policy: allowlist::CODEX,
    },
    KnownAgent {
        id: "gemini",
        policy: allowlist::GEMINI,
    },
    KnownAgent {
        id: "antigravity-acp",
        policy: allowlist::ANTIGRAVITY,
    },
    KnownAgent {
        id: "kimi-code",
        policy: allowlist::KIMI_CODE,
    },
    KnownAgent {
        id: "grok-build",
        policy: allowlist::GROK_BUILD,
    },
];

/// The known agent with this id.
pub fn known(id: &str) -> Option<&'static KnownAgent> {
    KNOWN_AGENTS.iter().find(|agent| agent.id == id)
}

/// The known agent with this id in the ACP registry, as `claude-acp` for the Claude Agent.
pub fn by_registry_id(id: &str) -> Option<&'static KnownAgent> {
    KNOWN_AGENTS.iter().find(|agent| agent.policy.id == id)
}

/// The problems of a settings file that gives the id of a known agent to a provider or to a
/// declared agent (L175): an entry `agents.<id>` with more than the switch, or `providers.<id>`.
/// `null` only clears the key and counts as nothing.
pub fn conflicts(values: &Map<String, Value>, file: &Path) -> Vec<SettingsError> {
    let entry = |section: &str, id: &str| {
        values
            .get(section)
            .and_then(Value::as_object)
            .and_then(|section| section.get(id))
            .filter(|value| !value.is_null())
            .cloned()
    };
    KNOWN_AGENTS
        .iter()
        .flat_map(|agent| {
            let declared = entry(agents::SECTION, agent.id).filter(|entry| {
                entry.as_object().is_some_and(|entry| {
                    entry
                        .iter()
                        .any(|(name, value)| name != "enabled" && !value.is_null())
                })
            });
            let provider = entry(providers::SECTION, agent.id);
            [
                declared.map(|_| agents::SECTION),
                provider.map(|_| providers::SECTION),
            ]
            .into_iter()
            .flatten()
            .map(move |section| {
                agents::known_conflict(&format!("{section}.{}", agent.id), Some(file), agent)
            })
        })
        .collect()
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
    states: Mutex<HashMap<String, (AdapterState, LoginState)>>,
    checks: Mutex<HashMap<&'static str, Arc<tokio::sync::Mutex<()>>>>,
}

impl AgentStates {
    fn check(&self, id: &'static str) -> Arc<tokio::sync::Mutex<()>> {
        Arc::clone(
            self.checks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(id)
                .or_default(),
        )
    }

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

/// Restores the visible state if a catalog retry is cancelled during a shared agent check.
struct CheckState<'a> {
    runtime: &'a Runtime,
    id: &'static str,
    previous: (AdapterState, LoginState),
}

impl Drop for CheckState<'_> {
    fn drop(&mut self) {
        let (adapter, login) = self.runtime.inner.agent_states.get(self.id);
        if matches!(adapter, AdapterState::Installing | AdapterState::Updating) {
            self.runtime
                .adapter_changed(self.id, self.previous.0.clone());
        }
        if login == LoginState::Checking {
            self.runtime.login_changed(self.id, self.previous.1.clone());
        }
    }
}

impl Runtime {
    /// The latest completed probes of the local servers in the instance's settings.
    pub fn local_server_states(&self) -> Result<[crate::LocalServerState; 2], RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        Ok(self.inner.providers.local_server_states(&settings))
    }

    /// The state of every agent (#212): the known ones, in the selector's order, then the
    /// declared ones, each with its switch from the instance's settings and its adapter and login
    /// as the runtime last saw them. [`InstanceEvent::AgentsChanged`] tells when they change.
    pub fn agent_states(&self) -> Result<Vec<AgentState>, RuntimeError> {
        let settings = self.inner.live_settings(None)?;
        let declared = agents::ids(&settings)
            .into_iter()
            .filter(|id| matches!(agents::declared(&settings, id), Ok(Some(_))))
            .map(|id| (id.clone(), id));
        let builtin = KNOWN_AGENTS
            .iter()
            .map(|agent| (agent.id.to_owned(), agent.policy.name.to_owned()));
        Ok(builtin
            .chain(declared)
            .map(|(id, name)| {
                let (adapter, login) = self.inner.agent_states.get(&id);
                let adapter = if known(&id).is_some() {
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

    /// What the app does with the agents when it opens (L142), in the background, all at once:
    /// loads the catalogs of the providers with a credential; for each known agent that is on,
    /// installs its adapter from the registry, or updates it, and asks its login (`auth/status`).
    /// A known agent counts as on when the instance or a registered workspace turns it on.
    /// For declared agents, only the instance's settings supply commands for the login check
    /// (L177, I07). The login check has `agents.login_check_timeout` seconds (L178), after which
    /// its process ends and the login fails. A failure goes to the agent's state.
    pub async fn detect_agents(&self) {
        let (instance, workspaces) = match self.detection_settings().await {
            Ok(settings) => settings,
            Err(error) => {
                tracing::warn!(%error, "the agents were not detected: the settings could not be read");
                return;
            }
        };
        let patience = login_check_timeout(&instance);
        let mut checks = tokio::task::JoinSet::new();
        for agent in KNOWN_AGENTS.iter().filter(|agent| {
            enabled(&instance, agent.id)
                || workspaces
                    .iter()
                    .any(|settings| enabled(settings, agent.id))
        }) {
            let runtime = self.clone();
            checks.spawn(async move { runtime.check_agent(agent, patience).await });
        }
        for (id, declaration) in declared_on(&instance) {
            let runtime = self.clone();
            checks.spawn(async move { runtime.check_declared(&id, declaration, patience).await });
        }
        let runtime = self.clone();
        let settings = instance.clone();
        checks.spawn(async move {
            runtime.inner.providers.probe_local_servers(&settings).await;
        });
        let runtime = self.clone();
        checks.spawn(async move { runtime.inner.providers.load_catalogs(&instance).await });
        while checks.join_next().await.is_some() {}
    }

    /// Checks the known agent `id` again, as the detection does at the opening, if the instance
    /// turns it on: installs or updates its adapter and asks its login, then tells its state. The
    /// onboarding's "Check Sign-in" (#214) and the "Refresh Account" ask this way. An agent that is
    /// off keeps its state; an id that is not of a known agent gives none.
    pub async fn refresh_agent(&self, id: &str) -> Option<AgentState> {
        known(id)?;
        match self.inner.live_settings(None) {
            Ok(instance) => self.refresh_agent_in(id, &instance).await,
            Err(error) => tracing::warn!(%error, agent = id, "the agent was not checked again"),
        }
        self.agent_states()
            .ok()?
            .into_iter()
            .find(|state| state.id == id)
    }

    pub(crate) async fn refresh_agent_in(&self, id: &str, settings: &Settings) {
        if let Some(agent) = known(id).filter(|_| enabled(settings, id)) {
            self.check_agent(agent, login_check_timeout(settings)).await;
        }
    }

    /// A probe that began before the terminal closed may have seen the old account.
    pub(crate) async fn refresh_agent_after_sign_in(
        &self,
        agent: &KnownAgent,
    ) -> Option<AgentState> {
        let check = self.inner.agent_states.check(agent.id);
        let _active = check.lock().await;
        let settings = self.inner.live_settings(None).ok()?;
        if enabled(&settings, agent.id) {
            self.probe_agent_login(agent, login_check_timeout(&settings))
                .await;
        }
        self.agent_states()
            .ok()?
            .into_iter()
            .find(|state| state.id == agent.id)
    }

    /// The instance's settings and, for known agents' switches, the effective settings of each
    /// registered workspace that can be read.
    async fn detection_settings(&self) -> Result<(Settings, Vec<Settings>), RuntimeError> {
        let instance = self.inner.live_settings(None)?;
        let roots = self
            .inner
            .db
            .run(|db| {
                db.list_workspaces()?
                    .iter()
                    .map(|workspace| db.workspace_root(workspace.id))
                    .collect::<Result<Vec<_>, _>>()
            })
            .await?;
        let mut workspaces = Vec::new();
        for root in roots.into_iter().flatten() {
            match self.inner.live_settings(Some(&root)) {
                Ok(settings) => workspaces.push(settings),
                Err(error) => tracing::warn!(
                    %error,
                    root = %root.display(),
                    "the agents of a workspace were not detected"
                ),
            }
        }
        Ok((instance, workspaces))
    }

    /// Installs or updates the adapter of the known agent and asks its login, in a process of its
    /// own that ends right after.
    async fn check_agent(&self, agent: &KnownAgent, patience: Duration) {
        let check = self.inner.agent_states.check(agent.id);
        let Ok(_active) = check.try_lock() else {
            // Startup, onboarding and catalog retry share a probe already checking this agent.
            drop(check.lock().await);
            return;
        };
        let _state = CheckState {
            runtime: self,
            id: agent.id,
            previous: self.inner.agent_states.get(agent.id),
        };
        self.probe_agent_login(agent, patience).await;
    }

    async fn probe_agent_login(&self, agent: &KnownAgent, patience: Duration) {
        let Some((started, deadline)) = self.start_adapter(agent, patience).await else {
            return;
        };
        let login = probe_login(started, deadline, agent.policy.name, agent.id, patience).await;
        self.login_changed(agent.id, login);
    }

    /// Asks the login of the declared agent `id` in a process of its own that ends right after,
    /// with its command as it is (L177).
    async fn check_declared(&self, id: &str, declaration: Declaration, patience: Duration) {
        let command = match self.inner.agents.probe_command(id, &declaration).await {
            Ok(command) => command,
            Err(failure) => {
                self.login_changed(
                    id,
                    LoginState::Failed {
                        reason: failure.message,
                    },
                );
                return;
            }
        };
        self.login_changed(id, LoginState::Checking);
        let deadline = Instant::now() + patience;
        let started = answer(deadline, "initialize", Agent::start(command)).await;
        let login = probe_login(started, deadline, id, id, patience).await;
        self.login_changed(id, login);
    }

    /// Starts the agent as the startup check does, for its "Sign In" to read the login it
    /// offers (L194); `None` when its adapter could not be installed.
    pub(crate) async fn start_sign_in_probe(
        &self,
        agent: &KnownAgent,
        settings: &Settings,
    ) -> Option<Result<Agent, Error>> {
        let (started, _) = self
            .start_adapter(agent, login_check_timeout(settings))
            .await?;
        Some(started)
    }

    /// Starts a fresh probe process, installing or updating the adapter when needed, with the
    /// deadline of the login check, which starts with the process.
    async fn start_adapter(&self, agent: &KnownAgent, patience: Duration) -> Option<Probe> {
        let agents = &self.inner.agents;
        let environment = match agents.environment().await {
            Ok(environment) => environment,
            Err(failure) => {
                self.adapter_changed(agent.id, failed(failure.message, None));
                return None;
            }
        };
        if agent.id == claude_agent::PROVIDER
            && let Some(path) =
                (agents.env())(trama_acp::EXECUTABLE_ENV).filter(|path| !path.is_empty())
        {
            let installation = Installation::from_override(path.as_ref());
            let (adapter, installation) = match installation {
                Ok(installation) => (
                    AdapterState::Installed { version: None },
                    Some(installation.environment(environment)),
                ),
                Err(error) => (failed(error.to_string(), None), None),
            };
            self.adapter_changed(agent.id, adapter);
            return Some(self.start_probe(agent.id, installation?, patience).await);
        }
        let installer = agents.installer(agent).environment(environment);
        self.start_registry_adapter(agent, &installer, patience)
            .await
    }

    async fn start_registry_adapter(
        &self,
        agent: &KnownAgent,
        installer: &Installer,
        patience: Duration,
    ) -> Option<Probe> {
        let current = installer.current();
        let working = if current.is_some() {
            AdapterState::Updating
        } else {
            AdapterState::Installing
        };
        self.adapter_changed(agent.id, working);
        let outcome = match current {
            Some(current) => match installer.update().await {
                Ok(Some(update)) => {
                    return Some(self.start_update(agent, installer, update, patience).await);
                }
                Ok(None) => Ok(installer.current().unwrap_or(current)),
                Err(error) => Err(error),
            },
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
                let installed = kept
                    .as_ref()
                    .and_then(Installation::version)
                    .map(str::to_owned);
                (failed(error.to_string(), installed), kept)
            }
        };
        self.adapter_changed(agent.id, adapter);
        Some(self.start_probe(agent.id, installation?, patience).await)
    }

    async fn start_probe(&self, id: &str, installation: Installation, patience: Duration) -> Probe {
        self.login_changed(id, LoginState::Checking);
        let deadline = Instant::now() + patience;
        let started = answer(deadline, "initialize", installation.start()).await;
        (started, deadline)
    }

    async fn start_update(
        &self,
        agent: &KnownAgent,
        installer: &Installer,
        update: Update,
        patience: Duration,
    ) -> Probe {
        self.login_changed(agent.id, LoginState::Checking);
        let deadline = Instant::now() + patience;
        let started = update.start_until(Some(deadline)).await;
        let adapter = match &started {
            Ok(started) => {
                let version = started.installation.version().map(str::to_owned);
                match &started.failed_update {
                    Some(error) => failed(
                        probe_failure(agent.policy.name, agent.id, error, patience),
                        version,
                    ),
                    None => AdapterState::Installed { version },
                }
            }
            Err(error) => failed(
                probe_failure(agent.policy.name, agent.id, error, patience),
                installer
                    .current()
                    .as_ref()
                    .and_then(Installation::version)
                    .map(str::to_owned),
            ),
        };
        self.adapter_changed(agent.id, adapter);
        (started.map(|started| started.agent), deadline)
    }

    /// Turns on, once, the known agents that already have threads (L143): the first time the app
    /// opens with the agents' switch, each one whose `agents.<id>.enabled` the instance's settings
    /// do not set gets `true` there. Later calls do nothing. An agent that became known later, as
    /// Grok Build (L180), has a change of its own, which runs once even where the first one already
    /// ran.
    pub async fn enable_agents_with_threads(&self) -> Result<(), RuntimeError> {
        let pending = self
            .inner
            .db
            .run(|db| {
                let mut pending = Vec::new();
                for migration in AGENT_MIGRATIONS {
                    if db.settings_migration_pending(migration.name)? {
                        pending.push(migration);
                    }
                }
                if pending.is_empty() {
                    return Ok(None);
                }
                Ok(Some((pending, db.turn_providers()?)))
            })
            .await?;
        let Some((pending, providers)) = pending else {
            return Ok(());
        };
        let ids: Vec<&'static str> = providers
            .iter()
            .filter_map(|provider| known(provider))
            .filter(|agent| pending.iter().any(|migration| migration.covers(agent)))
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
            .run(move |db| {
                pending
                    .iter()
                    .try_for_each(|migration| db.finish_settings_migration(migration.name))
            })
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

    fn adapter_changed(&self, id: &str, adapter: AdapterState) {
        self.inner.agent_states.set_adapter(id, adapter);
        self.agents_changed();
    }

    pub(crate) fn login_changed(&self, id: &str, login: LoginState) {
        self.inner.agent_states.set_login(id, login);
        self.agents_changed();
    }
}

/// A one-time change that turns on the known agents with threads, and the agents it covers.
#[derive(Debug, Clone, Copy)]
struct AgentMigration {
    name: &'static str,
    /// The only agent it covers; `None` covers every known agent.
    only: Option<&'static str>,
}

impl AgentMigration {
    fn covers(self, agent: &KnownAgent) -> bool {
        self.only.is_none_or(|id| id == agent.id)
    }
}

/// The changes that turn on the known agents with threads (L143, L180).
const AGENT_MIGRATIONS: [AgentMigration; 2] = [
    AgentMigration {
        name: ENABLE_AGENTS_WITH_THREADS,
        only: None,
    },
    AgentMigration {
        name: ENABLE_GROK_BUILD_WITH_THREADS,
        only: Some(allowlist::GROK_BUILD.id),
    },
];

/// Sets `agents.<id>.enabled` to `true` for each id whose entry does not set it.
fn turn_on(values: &mut Map<String, Value>, ids: &[&str]) {
    let Some(section) = object_or_null(values.entry(agents::SECTION).or_insert(Value::Null)) else {
        return;
    };
    for id in ids {
        if let Some(entry) = object_or_null(section.entry(*id).or_insert(Value::Null)) {
            let enabled = entry.entry("enabled").or_insert(Value::Null);
            if enabled.is_null() {
                *enabled = Value::Bool(true);
            }
        }
    }
}

fn object_or_null(value: &mut Value) -> Option<&mut Map<String, Value>> {
    if value.is_null() {
        *value = Value::Object(Map::new());
    }
    value.as_object_mut()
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

/// The probe process of an agent, or why it did not start, with the deadline of its login check.
type Probe = (Result<Agent, Error>, Instant);

/// Reads the login within the probe deadline and closes the probe process.
async fn probe_login(
    started: Result<Agent, Error>,
    deadline: Instant,
    name: &str,
    id: &str,
    patience: Duration,
) -> LoginState {
    let status = match started {
        Ok(agent) => answer(deadline, "auth/status", agent.auth_status()).await,
        Err(error) => Err(error),
    };
    match status {
        Ok(status) => login_state(status.state),
        Err(error) => login_failure(name, id, &error, patience),
    }
}

/// What `request` answers, or [`Error::NoAnswer`] once the deadline passes.
async fn answer<T>(
    deadline: Instant,
    method: &'static str,
    request: impl Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::time::timeout_at(deadline, request)
        .await
        .unwrap_or(Err(Error::NoAnswer { method }))
}

/// How long the login check of the app's opening waits for each agent (L178):
/// `agents.login_check_timeout` of the instance's settings, 30 seconds without it.
fn login_check_timeout(settings: &Settings) -> Duration {
    let seconds = settings
        .get_at::<u64>(&[agents::SECTION, agents::LOGIN_CHECK_TIMEOUT])
        .ok()
        .flatten()
        .unwrap_or(DEFAULT_LOGIN_CHECK_TIMEOUT);
    Duration::from_secs(seconds)
}

/// The default of `agents.login_check_timeout`, in seconds.
const DEFAULT_LOGIN_CHECK_TIMEOUT: u64 = 30;

/// The declared agents that are on in the instance's settings.
fn declared_on(instance: &Settings) -> impl Iterator<Item = (String, Declaration)> + '_ {
    agents::ids(instance)
        .into_iter()
        .filter(move |id| enabled(instance, id))
        .filter_map(move |id| {
            let declaration = agents::declared(instance, &id).ok().flatten()?;
            Some((id, declaration))
        })
}

fn login_failure(name: &str, id: &str, error: &Error, patience: Duration) -> LoginState {
    match error {
        Error::Authentication { .. } => LoginState::SignedOut,
        _ => LoginState::Failed {
            reason: probe_failure(name, id, error, patience),
        },
    }
}

fn probe_failure(name: &str, id: &str, error: &Error, patience: Duration) -> String {
    match error {
        Error::Rejected { method, code, .. } => {
            format!("O {name} recusou `{method}` (erro ACP {code}).")
        }
        Error::Authentication { .. } => format!("O {name} precisa de login."),
        Error::NoAnswer { .. } => format!(
            "O {name} não respondeu à consulta do login em {} s.",
            patience.as_secs()
        ),
        _ => agents::failure(id, error).message,
    }
}
