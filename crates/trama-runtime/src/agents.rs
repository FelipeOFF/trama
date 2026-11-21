//! Os agentes externos do runtime (H02, H35): o Claude Agent e os agentes ACP declarados nas
//! settings, em `agents.<id>`.
//!
//! Cada agente sobe uma vez por runtime, no primeiro turno dele, com o ambiente do login shell da
//! pessoa sem a chave de API da Anthropic (G06). Um agente declarado sobe com o comando, os
//! argumentos e o ambiente extra da declaração, que entram por cima do login shell. O Trama não
//! instala agentes declarados: o comando é um caminho ou um nome procurado no `PATH` com que o
//! agente sobe, o do ambiente extra quando ele o troca, senão o do login shell. As threads dividem
//! o processo de cada agente, cada uma com a sua sessão, que o runtime guarda aberta entre os
//! turnos.
//!
//! O `_meta.claudeCode` e as exclusões de instruções da G16 só vão ao Claude Agent.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use trama_acp::{
    Agent, AgentCommand, Error, Failure, Session, login_shell_environment, user_shell,
};
use trama_core::{FailureCategory, ThreadId};

use crate::agent_title::TitleTask;
use crate::bridge::Bridge;
use crate::claude_agent::{self, model_option, offers};
use crate::options::EnvLookup;
use crate::{Instance, ModelSpec, Options, RuntimeError, Settings, SettingsError, auth, providers};

/// A seção das settings com os agentes declarados.
pub const SECTION: &str = "agents";

/// Um agente ACP declarado nas settings: o comando que o sobe, os argumentos e o ambiente extra.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Declaration {
    /// Um caminho, ou um nome procurado no `PATH` com que o agente sobe: o do `env`, quando ele o
    /// declara, senão o do login shell.
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    /// As variáveis que entram por cima do ambiente do login shell.
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

/// Se o provider `id` é um agente externo: o Claude Agent ou um agente declarado nas settings.
pub fn external(settings: &Settings, id: &str) -> Result<bool, SettingsError> {
    Ok(id == claude_agent::PROVIDER || declared(settings, id)?.is_some())
}

/// A declaração do agente `id` nas settings, se há uma.
///
/// Um id que já é de um provider, do Claude Agent ou de uma credencial, como a da `TypeSafe`, uma
/// seção `agents` que não é um objeto, uma declaração sem comando, ou um argumento ou variável
/// que o processo não aceita, não vale.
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
    if !settings.keys(SECTION).iter().any(|declared| declared == id) {
        return Ok(None);
    }
    let key = format!("{SECTION}.{id}");
    if id == claude_agent::PROVIDER || providers::exists(id, settings) {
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
    let Some(declaration) = settings.get_at::<Declaration>(&[SECTION, id])? else {
        return Ok(None);
    };
    if declaration.command.trim().is_empty() {
        return Err(SettingsError::invalid(
            &key,
            None,
            "o `command` precisa dizer o executável do agente",
        ));
    }
    if declaration.args.iter().any(|arg| arg.contains('\0')) {
        return Err(SettingsError::invalid(
            &key,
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
            &key,
            None,
            "o nome de uma variável de ambiente não pode ter `=` nem o byte NUL",
        ));
    }
    if declaration.env.values().any(|value| value.contains('\0')) {
        return Err(SettingsError::invalid(
            &key,
            None,
            "o valor de uma variável de ambiente não pode ter o byte NUL",
        ));
    }
    Ok(Some(declaration))
}

/// Os agentes externos de um runtime: o Claude Agent e os declarados que já subiram, com as
/// sessões abertas das threads.
pub struct Agents {
    installs: PathBuf,
    env: EnvLookup,
    environment: Option<BTreeMap<OsString, OsString>>,
    claude: tokio::sync::Mutex<Option<Agent>>,
    /// Cada agente declarado que subiu, com a declaração com que ele subiu.
    declared: tokio::sync::Mutex<HashMap<String, (Declaration, Agent)>>,
    /// A sessão aberta de cada thread, com o agente dela.
    sessions: Mutex<HashMap<ThreadId, (String, Session)>>,
    titles: Mutex<HashMap<ThreadId, TitleTask>>,
}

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
            env: options.env.clone(),
            environment: options.agent_environment.clone(),
            claude: tokio::sync::Mutex::new(None),
            declared: tokio::sync::Mutex::new(HashMap::new()),
            sessions: Mutex::new(HashMap::new()),
            titles: Mutex::new(HashMap::new()),
        }
    }

    /// Prepara o turno no agente externo do modelo: o Claude Agent ou o agente declarado com o id
    /// do provider. Sobe o agente, se ele ainda não subiu, e confere o modelo entre os que ele
    /// oferece. `None` quando o provider não é um agente externo.
    ///
    /// Um modelo que o agente não oferece é recusado antes de a thread nascer. O agente que não
    /// sobe ou não responde, como sem login ou com um comando que não existe, não impede o turno:
    /// ele termina com a falha.
    pub async fn prepare(
        &self,
        spec: &ModelSpec,
        checkout: &Path,
        settings: &Settings,
    ) -> Result<Option<Result<Agent, Failure>>, RuntimeError> {
        let declaration = declared(settings, &spec.provider)?;
        let started = if spec.provider == claude_agent::PROVIDER {
            self.claude().await
        } else if let Some(declaration) = declaration {
            self.declared(&spec.provider, declaration).await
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
            && !offers(option, &spec.model)
        {
            return Err(RuntimeError::UnknownModel {
                provider: spec.provider.clone(),
                model: spec.model.clone(),
            });
        }
        Ok(Some(Ok(agent)))
    }

    /// O agente do turno que a fila abre depois de um turno do `provider` (H53): o declarado sobe
    /// de novo quando a declaração dele mudou nas settings, e o processo anterior acaba quando os
    /// turnos e as sessões que ainda o usam terminam. Sem uma declaração que valha, fica o agente
    /// do turno anterior.
    pub async fn reload(
        &self,
        provider: &str,
        agent: Result<Agent, Failure>,
        settings: &Settings,
    ) -> Result<Agent, Failure> {
        match declared(settings, provider) {
            Ok(Some(declaration)) => self.declared(provider, declaration).await,
            _ => agent,
        }
    }

    /// O Claude Agent do runtime, subindo-o na primeira vez. Quem chega enquanto ele sobe espera
    /// e usa o mesmo.
    async fn claude(&self) -> Result<Agent, Failure> {
        let mut slot = self.claude.lock().await;
        if let Some(agent) = slot.as_ref() {
            return Ok(agent.clone());
        }
        let environment = self.environment().await?;
        let agent = claude_agent::start(&self.installs, &self.env, environment).await?;
        *slot = Some(agent.clone());
        drop(slot);
        Ok(agent)
    }

    /// O agente declarado `id`, subindo-o na primeira vez ou quando a declaração muda.
    async fn declared(&self, id: &str, declaration: Declaration) -> Result<Agent, Failure> {
        let mut started = self.declared.lock().await;
        if let Some((current, agent)) = started.get(id)
            && *current == declaration
        {
            return Ok(agent.clone());
        }
        // As sessões do processo da declaração anterior não continuam no novo.
        self.sessions()
            .retain(|_, (provider, _)| provider.as_str() != id);
        let mut environment = self.environment().await?;
        environment.extend(
            declaration
                .env
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        );
        let program = resolve(id, &declaration, &environment)?;
        let command = declaration
            .args
            .iter()
            .fold(AgentCommand::new(program), AgentCommand::arg)
            .envs(environment);
        let agent = Agent::start(command)
            .await
            .map_err(|error| failure(id, &error))?;
        started.insert(id.to_owned(), (declaration, agent.clone()));
        drop(started);
        Ok(agent)
    }

    /// O ambiente dos agentes: o das opções ou o do login shell da pessoa (G06).
    async fn environment(&self) -> Result<BTreeMap<OsString, OsString>, Failure> {
        match &self.environment {
            Some(environment) => Ok(environment.clone()),
            None => login_shell_environment(&user_shell())
                .await
                .map_err(|error| Failure::new(FailureCategory::Unknown, error.to_string())),
        }
    }

    /// A sessão aberta da thread no agente `provider`, que sai daqui enquanto o turno a usa. A de
    /// outro agente, de quando a thread usava outro, é descartada.
    pub fn take_session(&self, thread: ThreadId, provider: &str) -> Option<Session> {
        let kept = self.sessions().remove(&thread);
        kept.and_then(|(owner, session)| (owner == provider).then_some(session))
    }

    /// Guarda a sessão da thread no agente `provider` aberta para o próximo turno.
    pub fn keep_session(&self, thread: ThreadId, provider: &str, session: Session) {
        self.sessions()
            .insert(thread, (provider.to_owned(), session));
    }

    pub fn watch_title(&self, db: Bridge, thread: ThreadId, session: &Session) {
        let mut titles = self.titles.lock().unwrap_or_else(PoisonError::into_inner);
        titles.remove(&thread);
        titles.insert(thread, TitleTask::watch(db, thread, session));
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, (String, Session)>> {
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
/// manda entrar pelo `trama auth login`; um agente declarado, pelo próprio agente.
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
