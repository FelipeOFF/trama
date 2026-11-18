//! O Claude Agent no runtime (H02): o agente externo que roda o turno inteiro pelo ACP.
//!
//! O agente fica instalado no diretório da instância, ou é o executável de
//! `TRAMA_CLAUDE_ACP_EXECUTABLE` (G05), e sobe uma vez por runtime, com o ambiente do login shell
//! da pessoa (G06). As threads dividem esse processo, cada uma com a sua sessão, que o runtime
//! guarda aberta entre os turnos.

use std::collections::{BTreeMap, HashMap};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use trama_acp::install::{Installation, Installer};
use trama_acp::{
    Agent, EXECUTABLE_ENV, Error, Failure, Session, login_shell_environment, user_shell,
};
use trama_core::external::{ConfigCategory, ConfigChoices, ConfigOption, ConfigValue};
use trama_core::{FailureCategory, ThreadId};

use crate::agent_title::TitleTask;
use crate::bridge::Bridge;
use crate::options::EnvLookup;
use crate::{Instance, ModelSpec, Options, RuntimeError};

/// O id do Claude Agent no modelo, `claude-agent/<modelo>`.
pub const PROVIDER: &str = "claude-agent";

/// O Claude Agent de um runtime: um processo, que sobe no primeiro turno, e as sessões abertas das
/// threads.
pub struct ClaudeAgent {
    installs: PathBuf,
    env: EnvLookup,
    environment: Option<BTreeMap<OsString, OsString>>,
    agent: tokio::sync::Mutex<Option<Agent>>,
    sessions: Mutex<HashMap<ThreadId, Session>>,
    titles: Mutex<HashMap<ThreadId, TitleTask>>,
}

impl std::fmt::Debug for ClaudeAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ClaudeAgent")
            .field("installs", &self.installs)
            .finish_non_exhaustive()
    }
}

impl ClaudeAgent {
    pub fn new(instance: &Instance, options: &Options) -> Self {
        Self {
            installs: instance.agents(),
            env: options.env.clone(),
            environment: options.agent_environment.clone(),
            agent: tokio::sync::Mutex::new(None),
            sessions: Mutex::new(HashMap::new()),
            titles: Mutex::new(HashMap::new()),
        }
    }

    /// Prepara o turno no modelo pedido: sobe o agente, se ele ainda não subiu, e confere o
    /// modelo entre os que ele oferece.
    ///
    /// Um modelo que o agente não oferece é recusado antes de a thread nascer. O agente que não
    /// sobe ou não responde, como sem login, não impede o turno: ele termina com a falha.
    pub async fn prepare(
        &self,
        spec: &ModelSpec,
        checkout: &Path,
    ) -> Result<Result<Agent, Failure>, RuntimeError> {
        let agent = match self.agent().await {
            Ok(agent) => agent,
            Err(failure) => return Ok(Err(failure)),
        };
        let options = match agent.session_options(checkout).await {
            Ok(options) => options,
            Err(error) => return Ok(Err(failure(&error))),
        };
        if let Some(option) = options.as_deref().and_then(model_option)
            && !offers(option, &spec.model)
        {
            return Err(RuntimeError::UnknownModel {
                provider: spec.provider.clone(),
                model: spec.model.clone(),
            });
        }
        Ok(Ok(agent))
    }

    /// O agente do runtime, subindo-o na primeira vez. Quem chega enquanto ele sobe espera e usa
    /// o mesmo.
    async fn agent(&self) -> Result<Agent, Failure> {
        let mut slot = self.agent.lock().await;
        if let Some(agent) = slot.as_ref() {
            return Ok(agent.clone());
        }
        let agent = self.start().await?;
        *slot = Some(agent.clone());
        drop(slot);
        Ok(agent)
    }

    /// Sobe o agente: o executável de `TRAMA_CLAUDE_ACP_EXECUTABLE` ou o instalado no diretório
    /// da instância, instalado agora se falta.
    async fn start(&self) -> Result<Agent, Failure> {
        let environment = match &self.environment {
            Some(environment) => environment.clone(),
            None => login_shell_environment(&user_shell())
                .await
                .map_err(|error| failure(&error))?,
        };
        let installation = match (self.env)(EXECUTABLE_ENV).filter(|path| !path.is_empty()) {
            Some(path) => Installation::from_override(OsStr::new(&path))
                .map_err(|error| Failure::new(FailureCategory::Unknown, error.to_string()))?,
            None => Installer::new(&self.installs)
                .environment(environment.clone())
                .install()
                .await
                .map_err(|error| failure(&Error::from(error)))?,
        };
        installation
            .environment(environment)
            .start()
            .await
            .map_err(|error| failure(&error))
    }

    /// A sessão aberta da thread, que sai daqui enquanto o turno a usa.
    pub fn take_session(&self, thread: ThreadId) -> Option<Session> {
        self.sessions().remove(&thread)
    }

    /// Guarda a sessão da thread aberta para o próximo turno.
    pub fn keep_session(&self, thread: ThreadId, session: Session) {
        self.sessions().insert(thread, session);
    }

    pub fn watch_title(&self, db: Bridge, thread: ThreadId, session: &Session) {
        let mut titles = self.titles.lock().unwrap_or_else(PoisonError::into_inner);
        titles.remove(&thread);
        titles.insert(thread, TitleTask::watch(db, thread, session));
    }

    fn sessions(&self) -> MutexGuard<'_, HashMap<ThreadId, Session>> {
        self.sessions.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A config option de modelo da sessão, se o agente oferece uma (G10).
pub fn model_option(options: &[ConfigOption]) -> Option<&ConfigOption> {
    options
        .iter()
        .find(|option| option.category == Some(ConfigCategory::Model))
}

/// Se a opção de modelo tem `model` entre as escolhas.
fn offers(option: &ConfigOption, model: &str) -> bool {
    let ConfigValue::Select { choices, .. } = &option.value else {
        return false;
    };
    match choices {
        ConfigChoices::Ungrouped(choices) => choices.iter().any(|choice| choice.value == model),
        ConfigChoices::Grouped(groups) => groups
            .iter()
            .flat_map(|group| &group.choices)
            .any(|choice| choice.value == model),
    }
}

/// A falha do turno quando o agente não sobe ou não atende: sem login, `Authentication`, com o
/// comando que entra; o resto, `Unknown`, com a mensagem do erro (G08).
pub fn failure(error: &Error) -> Failure {
    match error {
        Error::Authentication { .. } => Failure::new(
            FailureCategory::Authentication,
            format!("{error}. Entre com `trama auth login {PROVIDER}`."),
        ),
        _ => Failure::new(FailureCategory::Unknown, error.to_string()),
    }
}
