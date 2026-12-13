//! Os agentes externos do runtime (H02, H35, L141): os agentes conhecidos, como o Claude Agent
//! ([`crate::known_agents`]), e os agentes ACP declarados nas settings, em `agents.<id>`.
//!
//! O Trama instala o adaptador de um agente conhecido pelo registry do ACP na primeira vez que ele
//! roda; o Claude Agent também pode ser o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE`.
//!
//! Cada agente sobe uma vez por runtime, no primeiro turno dele, com o ambiente do login shell da
//! pessoa sem a chave de API da Anthropic (G06). Um agente declarado sobe com o comando, os
//! argumentos e o ambiente extra da declaração, que entram por cima do login shell. O Trama não
//! instala agentes declarados: o comando é um caminho ou um nome procurado no `PATH` com que o
//! agente sobe, o do ambiente extra quando ele o troca, senão o do login shell. As threads dividem
//! o processo de cada agente, cada uma com a sua sessão, que o runtime guarda aberta entre os
//! turnos.
//!
//! O `_meta.claudeCode` e as exclusões de instruções da G16 só vão ao Claude Agent. O Trama
//! reconhece o Gemini CLI e o Antigravity pelo nome do arquivo do comando (`gemini` e `agy`), para
//! saber o que cada um carrega sozinho ([`Kind`]). O Gemini CLI sobe com o arquivo de settings de
//! sistema do Trama, numa pasta própria do agente dentro das instalações, gravado antes de o
//! processo subir com os hooks do checkout do turno (I49, I61). O Antigravity sobe sempre com
//! `--process-per-session`, que faz ele aceitar servidores MCP http (I66).

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use tempfile::TempDir;
use trama_acp::install::Installation;
use trama_acp::{
    Agent, AgentCommand, Error, Failure, GEMINI_SETTINGS_ENV, Session,
    login_shell_environment_within, user_shell,
};
use trama_core::{FailureCategory, ThreadId};

use crate::agent_title::TitleTask;
use crate::claude_agent::{self, model_option, offers};
use crate::known_agents::{KnownAgent, known};
use crate::options::EnvLookup;
use crate::{Instance, ModelSpec, Options, RuntimeError, Settings, SettingsError, auth, providers};

/// A seção das settings com os agentes declarados.
pub const SECTION: &str = "agents";

/// The configured model when the picker cannot discover model choices before a session opens.
pub const CONFIGURED_MODEL: &str = "default";

/// O que `agents.<id>` guarda: o interruptor e, num agente declarado, o comando que o sobe.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    #[serde(default)]
    pub enabled: Option<bool>,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
}

/// Um agente ACP declarado nas settings: o comando que o sobe, os argumentos e o ambiente extra.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// Um caminho, ou um nome procurado no `PATH` com que o agente sobe: o do `env`, quando ele o
    /// declara, senão o do login shell.
    pub command: String,
    pub args: Vec<String>,
    /// As variáveis que entram por cima do ambiente do login shell.
    pub env: BTreeMap<String, String>,
}

/// O nome do arquivo do comando do Gemini CLI.
const GEMINI_PROGRAM: &str = "gemini";

/// O nome do arquivo do comando do Antigravity CLI.
const ANTIGRAVITY_PROGRAM: &str = "agy";

/// O argumento com que o Antigravity sobe um processo por sessão e anuncia o transporte MCP http
/// (I66).
const PROCESS_PER_SESSION: &str = "--process-per-session";

/// O arquivo de settings de sistema que o Trama grava para o Gemini CLI, na pasta do agente.
const GEMINI_SETTINGS_FILE: &str = "system-settings.json";

/// Que agente um turno executa, para o Trama saber o que ele carrega sozinho e o que ele aceita
/// (I48, I49, I61 a I63).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    /// O Claude Agent, com a sobreposição do `_meta.claudeCode`.
    ClaudeAgent,
    /// O Gemini CLI, com o arquivo de settings de sistema que ele leria sem o Trama.
    Gemini { system_settings: PathBuf },
    /// O Antigravity CLI, que sobe sempre com `--process-per-session`.
    Antigravity,
    /// Outro agente ACP declarado.
    Other,
}

impl Kind {
    /// O agente declarado com o executável `program` e o ambiente `environment` com que ele sobe.
    fn of(program: &Path, environment: &BTreeMap<OsString, OsString>, system: &Path) -> Self {
        match program.file_name().and_then(OsStr::to_str) {
            Some(GEMINI_PROGRAM) => Self::Gemini {
                system_settings: environment
                    .get(OsStr::new(GEMINI_SETTINGS_ENV))
                    .map_or_else(|| gemini_system_settings(system), PathBuf::from),
            },
            Some(ANTIGRAVITY_PROGRAM) => Self::Antigravity,
            _ => Self::Other,
        }
    }
}

/// O arquivo de settings de sistema que o Gemini CLI leria sem o Trama, na raiz do sistema.
fn gemini_system_settings(system: &Path) -> PathBuf {
    let file = if cfg!(target_os = "macos") {
        "Library/Application Support/GeminiCli/settings.json"
    } else {
        "etc/gemini-cli/settings.json"
    };
    system.join(file)
}

/// Se o provider `id` é um agente externo: um agente conhecido ou um declarado nas settings.
pub fn external(settings: &Settings, id: &str) -> Result<bool, SettingsError> {
    Ok(known(id).is_some() || declared(settings, id)?.is_some())
}

/// What refuses the turn of an agent that is off (L176).
pub fn off_message(name: &str) -> String {
    format!("Turn on {name} in Settings to continue.")
}

/// The name of the external agent `id` when its switch is off (L176): the registry's name of a
/// known agent, the id of a declared one.
fn off(settings: &Settings, id: &str) -> Option<String> {
    (!crate::known_agents::enabled(settings, id))
        .then(|| known(id).map_or_else(|| id.to_owned(), |agent| agent.policy.name.to_owned()))
}

/// The key of `agents` with how long the login check of the app's opening waits (L178).
pub const LOGIN_CHECK_TIMEOUT: &str = "login_check_timeout";

/// The keys of `agents` that are options of the section, and not agents.
const OPTIONS: [&str; 1] = [LOGIN_CHECK_TIMEOUT];

/// The ids of the agents in `agents`, without the options of the section.
pub fn ids(settings: &Settings) -> Vec<String> {
    settings
        .keys(SECTION)
        .into_iter()
        .filter(|id| !OPTIONS.contains(&id.as_str()))
        .collect()
}

/// Why the entry `key` cannot take the id of the known agent (L175): a provider or a declared
/// agent with it.
pub fn known_conflict(key: &str, file: Option<&Path>, agent: &KnownAgent) -> SettingsError {
    let (id, name) = (agent.id, agent.policy.name);
    let message = if key.starts_with(SECTION) {
        format!(
            "`{id}` é o agente conhecido {name} do Trama, que só aceita o interruptor `enabled`; \
             declare o seu agente com outro id"
        )
    } else {
        format!("o id `{id}` é do agente conhecido {name} do Trama; dê outro id ao provider")
    };
    SettingsError::invalid(key, file, message)
}

/// A declaração do agente `id` nas settings, se há uma.
///
/// Um id que já é de um provider, de um agente conhecido ou de uma credencial, como a da
/// `TypeSafe`, uma seção `agents` que não é um objeto, uma declaração sem comando, ou um
/// argumento ou variável que o processo não aceita, não vale. Um agente conhecido só tem o
/// interruptor e não é declarado (L175).
pub fn declared(settings: &Settings, id: &str) -> Result<Option<Declaration>, SettingsError> {
    if let Some(section) = settings.get_at::<serde_json::Value>(&[SECTION])?
        && !section.is_object()
    {
        return Err(SettingsError::invalid(
            SECTION,
            None,
            "a seção `agents` precisa ser um objeto com os agentes declarados",
        ));
    }
    if !ids(settings).iter().any(|declared| declared == id) {
        return Ok(None);
    }
    let key = format!("{SECTION}.{id}");
    let Some(entry) = settings.get_at::<Entry>(&[SECTION, id])? else {
        return Ok(None);
    };
    if let Some(agent) = known(id) {
        if entry.command.is_none() && entry.args.is_empty() && entry.env.is_empty() {
            return Ok(None);
        }
        return Err(known_conflict(&key, None, agent));
    }
    if providers::exists(id, settings) {
        return Err(SettingsError::invalid(
            &key,
            None,
            format!("o id `{id}` já é de um provider do Trama; declare o agente com outro id"),
        ));
    }
    if auth::PROVIDERS
        .iter()
        .any(|provider| auth::provider_name(provider) == id)
    {
        return Err(SettingsError::invalid(
            &key,
            None,
            format!("o id `{id}` já é de uma credencial do Trama; declare o agente com outro id"),
        ));
    }
    let declaration = Declaration {
        command: entry.command.unwrap_or_default(),
        args: entry.args,
        env: entry.env,
    };
    checked(declaration, &key).map(Some)
}

/// A declaração, se o processo aceita o comando, os argumentos e o ambiente dela.
fn checked(declaration: Declaration, key: &str) -> Result<Declaration, SettingsError> {
    if declaration.command.trim().is_empty() {
        return Err(SettingsError::invalid(
            key,
            None,
            "o `command` precisa dizer o executável do agente",
        ));
    }
    if declaration.args.iter().any(|arg| arg.contains('\0')) {
        return Err(SettingsError::invalid(
            key,
            None,
            "um argumento do agente não pode ter o byte NUL",
        ));
    }
    if declaration
        .env
        .keys()
        .any(|name| name.contains(['=', '\0']))
    {
        return Err(SettingsError::invalid(
            key,
            None,
            "o nome de uma variável de ambiente não pode ter `=` nem o byte NUL",
        ));
    }
    if declaration.env.values().any(|value| value.contains('\0')) {
        return Err(SettingsError::invalid(
            key,
            None,
            "o valor de uma variável de ambiente não pode ter o byte NUL",
        ));
    }
    Ok(declaration)
}

/// Os agentes externos de um runtime: os conhecidos e os declarados que já subiram, com as
/// sessões abertas das threads.
pub struct Agents {
    installs: PathBuf,
    /// The instance, whose settings say how long the login shell has (L179).
    instance: Instance,
    /// O registry e o prefixo das releases no lugar dos públicos, como nos testes.
    registry: Option<(String, String)>,
    env: EnvLookup,
    environment: Option<BTreeMap<OsString, OsString>>,
    /// A pasta home de onde saem os arquivos da pessoa, como os hooks do Claude Code.
    home: Option<PathBuf>,
    /// A raiz de onde saem os arquivos de sistema dos agentes.
    system: PathBuf,
    /// Cada agente conhecido, quando já subiu.
    known: HashMap<&'static str, tokio::sync::Mutex<Option<Started>>>,
    /// Cada agente declarado que subiu, com a declaração com que ele subiu.
    declared: tokio::sync::Mutex<HashMap<String, Declared>>,
    /// A sessão aberta de cada thread, com o agente dela.
    sessions: Mutex<HashMap<ThreadId, OpenSession>>,
    titles: Mutex<HashMap<ThreadId, TitleTask>>,
}

struct OpenSession {
    provider: String,
    agent: Agent,
    session: Session,
}

/// Um agente declarado que subiu: a declaração com que ele subiu, o agente, que agente ele é e a
/// pasta das settings do Gemini CLI, que vive com ele.
struct Declared {
    declaration: Declaration,
    agent: Agent,
    kind: Kind,
    _files: Option<TempDir>,
}

/// Um agente conhecido que subiu: o agente, que agente ele é e a pasta das settings do Gemini
/// CLI, que vive com ele.
struct Started {
    agent: Agent,
    kind: Kind,
    _files: Option<TempDir>,
}

/// Onde o turno que sobe o agente roda: as settings e o checkout.
pub type Place<'a> = (&'a Settings, &'a Path);

impl std::fmt::Debug for Agents {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Agents")
            .field("installs", &self.installs)
            .finish_non_exhaustive()
    }
}

impl Agents {
    pub fn new(instance: &Instance, options: &Options) -> Self {
        Self {
            installs: instance.agents(),
            instance: instance.clone(),
            registry: options.agent_registry.clone(),
            env: options.env.clone(),
            environment: options.agent_environment.clone(),
            home: options.home.clone(),
            system: options.system_root.clone(),
            known: crate::known_agents::KNOWN_AGENTS
                .iter()
                .map(|agent| (agent.id, tokio::sync::Mutex::new(None)))
                .collect(),
            declared: tokio::sync::Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            titles: Mutex::new(HashMap::new()),
        }
    }

    /// Prepara o turno no agente externo do modelo: o agente declarado ou o conhecido com o id do
    /// provider. Sobe o agente, se ele ainda não subiu, e confere o modelo entre os que ele
    /// oferece. `None` quando o provider não é um agente externo.
    ///
    /// Um agente desligado (L176) e um modelo que o agente não oferece são recusados antes de a
    /// thread nascer, sem subir nem instalar o agente. O agente que não sobe ou não responde,
    /// como sem login ou com um comando que não existe, não impede o turno: ele termina com a
    /// falha.
    pub async fn prepare(
        &self,
        spec: &ModelSpec,
        checkout: &Path,
        settings: &Settings,
    ) -> Result<Option<Result<Agent, Failure>>, RuntimeError> {
        let declaration = declared(settings, &spec.provider)?;
        if declaration.is_none() && known(&spec.provider).is_none() {
            return Ok(None);
        }
        if let Some(name) = off(settings, &spec.provider) {
            return Err(RuntimeError::AgentOff {
                id: spec.provider.clone(),
                name,
            });
        }
        let started = if let Some(declaration) = declaration {
            self.declared(&spec.provider, declaration, (settings, checkout))
                .await
        } else if let Some(agent) = known(&spec.provider) {
            Box::pin(self.known(agent, (settings, checkout))).await
        } else {
            return Ok(None);
        };
        let agent = match started {
            Ok(agent) => agent,
            Err(failure) => return Ok(Some(Err(failure))),
        };
        let options = match agent.session_options(checkout).await {
            Ok(options) => options,
            Err(error) => return Ok(Some(Err(failure(&spec.provider, &error)))),
        };
        if let Some(option) = options.as_deref().and_then(model_option)
            && spec.model != CONFIGURED_MODEL
            && !offers(option, &spec.model)
        {
            return Err(RuntimeError::UnknownModel {
                provider: spec.provider.clone(),
                model: spec.model.clone(),
            });
        }
        Ok(Some(Ok(agent)))
    }

    /// The models the external agent `provider` offers a new session in `checkout` (#151): the
    /// choices of its model option. It starts the agent as a turn would, except a known agent
    /// whose adapter is not installed, which is never installed here; `None` when the agent has
    /// no model option or its adapter is not installed.
    pub async fn offered_models(
        &self,
        thread: ThreadId,
        provider: &str,
        checkout: &Path,
        settings: &Settings,
    ) -> Result<Option<Vec<trama_core::external::ConfigChoice>>, Failure> {
        let declaration = declared(settings, provider).ok().flatten();
        let options = match self.catalog_session_options(thread, provider, declaration.as_ref()) {
            Some(options) => Some(options),
            None => {
                self.probe_model_options(provider, declaration, (settings, checkout))
                    .await?
            }
        };
        let Some(option) = options.as_deref().and_then(model_option) else {
            return Ok(None);
        };
        let trama_core::external::ConfigValue::Select { choices, .. } = &option.value else {
            return Ok(None);
        };
        Ok(Some(match choices {
            trama_core::external::ConfigChoices::Ungrouped(choices) => choices.clone(),
            trama_core::external::ConfigChoices::Grouped(groups) => groups
                .iter()
                .flat_map(|group| group.choices.iter().cloned())
                .collect(),
        }))
    }

    async fn probe_model_options(
        &self,
        provider: &str,
        declaration: Option<Declaration>,
        place: Place<'_>,
    ) -> Result<Option<Vec<trama_core::external::ConfigOption>>, Failure> {
        let options = if let Some(declaration) = declaration {
            let probe = self.start_declared(provider, declaration, place).await?;
            probe.agent.session_options(place.1).await
        } else {
            let Some(probe) = self.catalog_agent(provider, place).await? else {
                return Ok(None);
            };
            probe.agent.session_options(place.1).await
        };
        options.map_err(|error| failure(provider, &error))
    }

    /// The picker owns its probe, so timing out can stop it without ending any turn.
    async fn catalog_agent(&self, id: &str, place: Place<'_>) -> Result<Option<Started>, Failure> {
        let Some(agent) = known(id) else {
            return Ok(None);
        };
        let installer = self.installer(agent);
        let installation = match (id, (self.env)(trama_acp::EXECUTABLE_ENV)) {
            (claude_agent::PROVIDER, Some(path)) if !path.is_empty() => Some(
                Installation::from_override(OsStr::new(&path))
                    .map_err(|error| Failure::new(FailureCategory::Unknown, error.to_string()))?,
            ),
            _ => installer.current(),
        };
        let Some(installation) = installation else {
            return Ok(None);
        };
        let environment = self.environment().await?;
        self.start_known_installation(agent, installation, environment, place)
            .await
            .map(Some)
    }

    fn catalog_session_options(
        &self,
        thread: ThreadId,
        provider: &str,
        declaration: Option<&Declaration>,
    ) -> Option<Vec<trama_core::external::ConfigOption>> {
        let agent = if let Some(declaration) = declaration {
            let started = self.declared.try_lock().ok()?;
            let active = started
                .get(provider)
                .filter(|active| &active.declaration == declaration)?;
            let agent = active.agent.clone();
            drop(started);
            Some(agent)
        } else {
            None
        };
        self.sessions()
            .get(&thread)
            .filter(|open| {
                open.provider == provider
                    && agent
                        .as_ref()
                        .is_none_or(|agent| open.agent.same_instance(agent))
            })
            .map(|open| open.session.config_options())
    }

    /// The config options of the external agent `provider` for the thread (#183): those of the
    /// thread's open session on it, when `open_first` and there is one, as they stand now; else
    /// those the agent offers a new session in the checkout. It starts the agent as
    /// [`Agents::offered_models`] does; `None` when `provider` is no agent or its adapter is not
    /// installed.
    pub async fn offered_options(
        &self,
        thread: ThreadId,
        provider: &str,
        (settings, checkout): Place<'_>,
        open_first: bool,
    ) -> Result<Option<Vec<trama_core::external::ConfigOption>>, Failure> {
        let started = match (declared(settings, provider), known(provider)) {
            (Ok(Some(declaration)), _) => {
                self.declared(provider, declaration, (settings, checkout))
                    .await
            }
            (Ok(None), Some(agent)) => {
                if !self.installed(agent) && !self.started(agent).await {
                    return Ok(None);
                }
                Box::pin(self.known(agent, (settings, checkout))).await
            }
            _ => return Ok(None),
        }?;
        let open = || {
            self.sessions()
                .get(&thread)
                .filter(|open| open.provider == provider && open.agent.same_instance(&started))
                .map(|open| open.session.config_options())
        };
        if open_first && let Some(options) = open() {
            return Ok(Some(options));
        }
        let options = started
            .session_options(checkout)
            .await
            .map_err(|error| failure(provider, &error))?;
        Ok(options.or_else(open))
    }

    /// O agente do turno que a fila abre depois de um turno do `provider` (H53): o declarado sobe
    /// de novo quando a declaração dele mudou nas settings, e o processo anterior acaba quando os
    /// turnos e as sessões que ainda o usam terminam. Um agente que foi desligado (L176) termina
    /// o turno com a recusa, sem subir.
    pub async fn reload(
        &self,
        provider: &str,
        agent: Result<Agent, Failure>,
        (settings, checkout): Place<'_>,
    ) -> Result<Agent, Failure> {
        let switched_off = settings
            .get_at::<bool>(&[SECTION, provider, "enabled"])
            .is_ok_and(|enabled| enabled == Some(false));
        if (switched_off || known(provider).is_some())
            && let Some(name) = off(settings, provider)
        {
            return Err(Failure::new(
                FailureCategory::InvalidRequest,
                off_message(&name),
            ));
        }
        match declared(settings, provider) {
            Ok(Some(declaration)) => {
                self.declared(provider, declaration, (settings, checkout))
                    .await
            }
            Ok(None) if let Some(known) = known(provider) => {
                Box::pin(self.known(known, (settings, checkout))).await
            }
            _ => agent,
        }
    }

    /// As variáveis de ambiente do processo, pelo seam do runtime.
    pub(crate) const fn env(&self) -> &EnvLookup {
        &self.env
    }

    /// O instalador do adaptador do agente conhecido, no registry do runtime.
    pub(crate) fn installer(&self, agent: &KnownAgent) -> trama_acp::install::Installer {
        let installer = trama_acp::install::Installer::for_agent(&self.installs, agent.policy);
        match &self.registry {
            Some((registry, releases)) => installer.registry_url(registry).releases_url(releases),
            None => installer,
        }
    }

    /// Se o adaptador do agente conhecido está instalado, ou se o Claude Agent é o executável de
    /// `TRAMA_CLAUDE_ACP_EXECUTABLE`.
    pub(crate) fn installed(&self, agent: &KnownAgent) -> bool {
        let overridden = agent.id == claude_agent::PROVIDER
            && (self.env)(trama_acp::EXECUTABLE_ENV).is_some_and(|path| !path.is_empty());
        overridden || self.installer(agent).current().is_some()
    }

    /// Se o agente conhecido já subiu neste runtime.
    async fn started(&self, agent: &KnownAgent) -> bool {
        match self.known.get(agent.id) {
            Some(slot) => slot.lock().await.is_some(),
            None => false,
        }
    }

    /// O agente conhecido do runtime, subindo-o na primeira vez, com o adaptador instalado agora
    /// se falta, para um turno em `place`. Quem chega enquanto ele sobe espera e usa o mesmo.
    async fn known(&self, agent: &KnownAgent, place: Place<'_>) -> Result<Agent, Failure> {
        let Some(slot) = self.known.get(agent.id) else {
            return Err(Failure::new(
                FailureCategory::Unknown,
                format!("o agente `{}` não é conhecido", agent.id),
            ));
        };
        let mut slot = slot.lock().await;
        if let Some(started) = slot.as_ref() {
            return Ok(started.agent.clone());
        }
        let environment = self.environment().await?;
        let started = if agent.id == claude_agent::PROVIDER {
            let installer = self.installer(agent);
            Started {
                agent: claude_agent::start(installer, &self.env, environment).await?,
                kind: Kind::ClaudeAgent,
                _files: None,
            }
        } else {
            self.start_known(agent, environment, place).await?
        };
        let running = started.agent.clone();
        *slot = Some(started);
        drop(slot);
        Ok(running)
    }

    /// Sobe um agente conhecido que não é o Claude Agent: o adaptador instalado, ou instalado
    /// agora, com o ambiente do login shell. O Gemini CLI sobe com o arquivo de settings de
    /// sistema do Trama, como o declarado.
    async fn start_known(
        &self,
        agent: &KnownAgent,
        environment: BTreeMap<OsString, OsString>,
        place: Place<'_>,
    ) -> Result<Started, Failure> {
        let installation = self
            .installer(agent)
            .environment(environment.clone())
            .install()
            .await
            .map_err(|error| failure(agent.id, &Error::from(error)))?;
        self.start_known_installation(agent, installation, environment, place)
            .await
    }

    async fn start_known_installation(
        &self,
        agent: &KnownAgent,
        installation: Installation,
        environment: BTreeMap<OsString, OsString>,
        place: Place<'_>,
    ) -> Result<Started, Failure> {
        let installation = installation.environment(environment.clone());
        let (installation, kind, files) =
            if agent.policy.id == trama_acp::install::allowlist::GEMINI.id {
                let system_settings = environment
                    .get(OsStr::new(GEMINI_SETTINGS_ENV))
                    .map_or_else(|| gemini_system_settings(&self.system), PathBuf::from);
                let (dir, file) = self.gemini_settings(agent.id, &system_settings, place)?;
                (
                    installation.gemini_cli(file),
                    Kind::Gemini { system_settings },
                    Some(dir),
                )
            } else {
                (installation, Kind::Other, None)
            };
        let started = installation
            .start()
            .await
            .map_err(|error| failure(agent.id, &error))?;
        Ok(Started {
            agent: started,
            kind,
            _files: files,
        })
    }

    /// Que agente o provider `provider` executa: o declarado que subiu com esse id, ou o
    /// conhecido.
    pub async fn kind(&self, provider: &str, agent: &Agent) -> Kind {
        if provider == claude_agent::PROVIDER {
            return Kind::ClaudeAgent;
        }
        if let Some(declared) = self.declared.lock().await.get(provider)
            && declared.agent.same_instance(agent)
        {
            return declared.kind.clone();
        }
        match self.known.get(provider) {
            Some(slot) => slot
                .lock()
                .await
                .as_ref()
                .filter(|started| started.agent.same_instance(agent))
                .map_or(Kind::Other, |started| started.kind.clone()),
            None => Kind::Other,
        }
    }

    /// O agente declarado `id`, subindo-o na primeira vez ou quando a declaração muda, para um
    /// turno em `place`.
    async fn declared(
        &self,
        id: &str,
        declaration: Declaration,
        place: Place<'_>,
    ) -> Result<Agent, Failure> {
        let mut started = self.declared.lock().await;
        if let Some(current) = started.get(id)
            && current.declaration == declaration
        {
            return Ok(current.agent.clone());
        }
        // As sessões do processo da declaração anterior não continuam no novo.
        self.sessions().retain(|_, open| open.provider != id);
        let declared = self.start_declared(id, declaration, place).await?;
        let agent = declared.agent.clone();
        started.insert(id.to_owned(), declared);
        drop(started);
        Ok(agent)
    }

    async fn start_declared(
        &self,
        id: &str,
        declaration: Declaration,
        place: Place<'_>,
    ) -> Result<Declared, Failure> {
        let (mut command, kind) = self.command(id, &declaration).await?;
        let files = match &kind {
            Kind::Gemini { system_settings } => {
                let (dir, file) = self.gemini_settings(id, system_settings, place)?;
                command = command.gemini_cli(file);
                Some(dir)
            }
            Kind::ClaudeAgent | Kind::Antigravity | Kind::Other => None,
        };
        let agent = Agent::start(command)
            .await
            .map_err(|error| failure(id, &error))?;
        Ok(Declared {
            declaration,
            agent,
            kind,
            _files: files,
        })
    }

    /// The command that starts the declared agent `id`, with what agent it is: the declaration's
    /// command, arguments and extra environment over the login shell's, and the
    /// `--process-per-session` of the Antigravity (I66).
    async fn command(
        &self,
        id: &str,
        declaration: &Declaration,
    ) -> Result<(AgentCommand, Kind), Failure> {
        let mut environment = self.environment().await?;
        environment.extend(
            declaration
                .env
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        );
        let program = resolve(id, declaration, &environment)?;
        let kind = Kind::of(&program, &environment, &self.system);
        let mut command = declaration
            .args
            .iter()
            .fold(AgentCommand::new(program), AgentCommand::arg)
            .envs(environment);
        if kind == Kind::Antigravity
            && !declaration
                .args
                .iter()
                .any(|arg| arg == PROCESS_PER_SESSION)
        {
            command = command.arg(PROCESS_PER_SESSION);
        }
        Ok((command, kind))
    }

    /// The command for the startup login probe (L177), without the turn's Gemini settings.
    pub(crate) async fn probe_command(
        &self,
        id: &str,
        declaration: &Declaration,
    ) -> Result<AgentCommand, Failure> {
        self.command(id, declaration)
            .await
            .map(|(command, _)| command)
    }

    /// A pasta e o arquivo de settings de sistema de um processo do Gemini CLI, gravado com os
    /// hooks do checkout do turno que o sobe: o `SessionEnd`, que ele dispara quando sai, roda os
    /// hooks que ele leu ao subir (I61).
    fn gemini_settings(
        &self,
        id: &str,
        system: &Path,
        (settings, checkout): Place<'_>,
    ) -> Result<(TempDir, PathBuf), Failure> {
        let failed = |error: std::io::Error| {
            Failure::new(
                FailureCategory::Unknown,
                format!(
                    "o agente `{id}` não subiu: o Trama não gravou as settings do Gemini CLI em {}: \
                     {error}",
                    self.installs.display()
                ),
            )
        };
        std::fs::create_dir_all(&self.installs).map_err(failed)?;
        let dir = tempfile::Builder::new()
            .prefix("gemini-cli-")
            .tempdir_in(&self.installs)
            .map_err(failed)?;
        let file = dir.path().join(GEMINI_SETTINGS_FILE);
        let translated =
            crate::gemini::translate(settings, (self.home.as_deref(), checkout), system, &[]);
        let text =
            serde_json::to_vec_pretty(&translated.overlay.settings).map_err(std::io::Error::from);
        std::fs::write(&file, text.map_err(failed)?).map_err(failed)?;
        Ok((dir, file))
    }

    /// O ambiente dos agentes: o das opções ou o do login shell da pessoa (G06).
    pub(crate) async fn environment(&self) -> Result<BTreeMap<OsString, OsString>, Failure> {
        match &self.environment {
            Some(environment) => Ok(environment.clone()),
            None => login_shell_environment_within(
                &user_shell(),
                crate::login_shell_timeout(&self.instance),
            )
            .await
            .map_err(|error| Failure::new(FailureCategory::Unknown, error.to_string())),
        }
    }

    /// A sessão aberta da thread no agente `provider`, que sai daqui enquanto o turno a usa. A de
    /// outro agente, de quando a thread usava outro, é descartada.
    pub fn take_session(&self, thread: ThreadId, provider: &str) -> Option<(Agent, Session)> {
        let open = self.sessions().remove(&thread)?;
        (open.provider == provider).then_some((open.agent, open.session))
    }

    pub fn open_session(&self, thread: ThreadId, provider: &str) -> Option<Session> {
        self.sessions()
            .get(&thread)
            .filter(|open| open.provider == provider && !open.session.has_ended())
            .map(|open| open.session.clone())
    }

    /// Drops the open session of the thread, whatever its agent: the thread's messages it saw
    /// changed, and the next turn opens a new one.
    pub fn forget_session(&self, thread: ThreadId) {
        self.sessions().remove(&thread);
    }

    /// Guarda a sessão da thread no agente `provider` aberta para o próximo turno.
    pub fn keep_session(&self, thread: ThreadId, provider: &str, agent: &Agent, session: Session) {
        self.sessions().insert(
            thread,
            OpenSession {
                provider: provider.to_owned(),
                agent: agent.clone(),
                session,
            },
        );
    }

    pub fn watch_title(&self, inner: &crate::runtime::Inner, thread: ThreadId, session: &Session) {
        let mut titles = self.titles.lock().unwrap_or_else(PoisonError::into_inner);
        titles.remove(&thread);
        titles.insert(
            thread,
            TitleTask::watch(inner.db.clone(), inner.events.clone(), thread, session),
        );
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, OpenSession>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// O executável do comando de um agente declarado: um caminho, como está, ou o primeiro com esse
/// nome no `PATH` do `environment` com que o agente sobe, o do login shell com o ambiente extra
/// da declaração por cima.
fn resolve(
    id: &str,
    declaration: &Declaration,
    environment: &BTreeMap<OsString, OsString>,
) -> Result<PathBuf, Failure> {
    let command = declaration.command.as_str();
    if command.contains('/') {
        return Ok(PathBuf::from(command));
    }
    environment
        .get(OsStr::new("PATH"))
        .into_iter()
        .flat_map(std::env::split_paths)
        .map(|dir| dir.join(command))
        .find(|candidate| executable(candidate))
        .ok_or_else(|| {
            let path = if declaration.env.contains_key("PATH") {
                format!("de `agents.{id}.env`")
            } else {
                "do login shell".to_owned()
            };
            Failure::new(
                FailureCategory::NotFound,
                format!(
                    "o agente `{id}` não subiu: o comando `{command}` não está no PATH {path}. O \
                     Trama não instala agentes declarados: instale o agente ou aponte \
                     `agents.{id}.command` para o executável"
                ),
            )
        })
}

pub fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
}

/// A falha do turno quando o agente não sobe ou não atende (G08). Sem login, o Claude Agent
/// manda entrar pelo `trama auth login`; outro agente, pelo próprio agente.
pub fn failure(provider: &str, error: &Error) -> Failure {
    if provider == claude_agent::PROVIDER {
        return claude_agent::failure(error);
    }
    match error {
        Error::Authentication { .. } => Failure::new(
            FailureCategory::Authentication,
            format!("{error}. Entre na conta pelo próprio agente `{provider}` e tente de novo."),
        ),
        _ => Failure::new(FailureCategory::Unknown, error.to_string()),
    }
}
