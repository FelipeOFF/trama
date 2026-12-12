//! O agente: um processo compartilhado entre as threads, que sobe de novo quando acaba (G06).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use agent_client_protocol::v2::schema;
use trama_core::ThreadId;
use trama_core::external::ConfigOption;

use crate::auth::AuthUpdates;
use crate::gemini::SettingsFile;
use crate::mcp::{self, Lookup, Transports};
use crate::process::{Ending, Process, StartReason, StderrTail};
use crate::session::Session;
use crate::{AgentCommand, Error, SessionBinding, SessionSetup, config, meta};

/// Quanto o Trama espera o agente parar o trabalho de uma sessão cancelada (G08).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Deadlines {
    /// Do `session/cancel` ao `idle` com `cancelled`. Passado o prazo, o Trama fecha a sessão.
    pub cancel: Duration,
    /// Do `session/close` à resposta dele. Passado o prazo, o Trama reinicia o agente.
    pub close: Duration,
}

impl Default for Deadlines {
    fn default() -> Self {
        Self {
            cancel: Duration::from_secs(10),
            close: Duration::from_secs(10),
        }
    }
}

/// Um agente ACP: um processo por agente, compartilhado entre as threads, com uma sessão por
/// thread (G06).
///
/// Quando o processo acaba, por falha ou porque o Trama o parou, o próximo uso sobe outro, com o
/// motivo em [`Agent::start_reason`]. As sessões abertas no processo que acabou não continuam no
/// novo.
///
/// Clonar é barato e compartilha o processo. Quando o último clone e a última [`Session`] dele
/// saem de cena, o grupo de processos do agente é morto inteiro.
#[derive(Debug, Clone)]
pub struct Agent {
    pub(crate) inner: Arc<Inner>,
}

#[derive(Debug)]
pub struct Inner {
    /// O comando que sobe cada processo, também para o login por terminal.
    pub(crate) command: AgentCommand,
    deadlines: Deadlines,
    /// Um processo sobe por vez: quem chega enquanto ele sobe espera e usa o mesmo.
    starting: tokio::sync::Mutex<()>,
    current: Mutex<Arc<Process>>,
    /// O fim do stderr do último processo, mesmo de um que não chegou a negociar o ACP.
    stderr: Arc<StderrTail>,
    /// O último estado do login que o agente informou (G11), de um processo ao outro.
    pub(crate) auth: AuthUpdates,
    installation: Option<crate::install::Installation>,
    /// O arquivo de settings de sistema do Gemini CLI, quando o agente é ele.
    gemini: Option<SettingsFile>,
}

impl Agent {
    /// Se os dois handles pertencem ao mesmo agente, inclusive depois de reiniciar o processo.
    pub fn same_instance(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Sobe o processo do agente e negocia o ACP v2 no `initialize` (G01), com os prazos
    /// padrão de cancelamento.
    ///
    /// Precisa ser chamado dentro de um runtime tokio: a conexão roda numa task própria.
    pub async fn start(command: AgentCommand) -> Result<Self, Error> {
        Self::start_with(command, Deadlines::default()).await
    }

    /// Como [`Agent::start`], com outros prazos de cancelamento.
    pub async fn start_with(command: AgentCommand, deadlines: Deadlines) -> Result<Self, Error> {
        Self::launch(command, deadlines, StartReason::FirstUse, None).await
    }

    pub(crate) async fn start_installed(
        installation: crate::install::Installation,
        reason: StartReason,
    ) -> Result<Self, Error> {
        Self::launch(
            installation.command().clone(),
            Deadlines::default(),
            reason,
            Some(installation),
        )
        .await
    }

    async fn launch(
        command: AgentCommand,
        deadlines: Deadlines,
        reason: StartReason,
        installation: Option<crate::install::Installation>,
    ) -> Result<Self, Error> {
        let stderr = Arc::new(StderrTail::default());
        let auth = AuthUpdates::new();
        let process = Process::start(
            &command,
            deadlines,
            reason,
            stderr.clone(),
            auth.clone(),
            installation.clone(),
            None,
        )
        .await?;
        let gemini = command.gemini_settings.as_deref().map(SettingsFile::new);
        Ok(Self {
            inner: Arc::new(Inner {
                command,
                deadlines,
                starting: tokio::sync::Mutex::new(()),
                current: Mutex::new(process),
                stderr,
                auth,
                installation,
                gemini,
            }),
        })
    }

    /// A versão que o processo atual do agente informou no `initialize`.
    pub fn version(&self) -> String {
        self.current().init.info.version.clone()
    }

    /// Se o processo atual do agente anuncia o transporte stdio do MCP: no v1, todo agente o fala.
    pub fn announces_mcp_stdio(&self) -> bool {
        Transports::of(&self.current().init).stdio()
    }

    /// Se o processo atual do agente retoma uma sessão por `session/resume`: o do ACP v1 não
    /// retoma, e cada reabertura abre uma sessão nova (H35).
    pub fn resumes_sessions(&self) -> bool {
        self.current().v1().is_none()
    }

    /// A versão do ACP que o processo atual do agente negociou (H35).
    pub fn protocol(&self) -> crate::Protocol {
        self.current().protocol()
    }

    /// Abre uma sessão para a thread no checkout montado dela (G04, G10), subindo o agente de
    /// novo se o processo acabou.
    pub async fn new_session(&self, thread: ThreadId, checkout: &Path) -> Result<Session, Error> {
        self.open_session(&SessionSetup::new(thread, checkout))
            .await
    }

    /// Abre uma sessão como a thread pede, com a config que ela quer (G10), subindo o agente de
    /// novo se o processo acabou.
    ///
    /// Valida as escolhas contra as opções anunciadas e envia as válidas no `session/new`
    /// ou por `session/set_config_option`, conforme a capability do agente. As recusadas ficam
    /// em [`Session::config_rejections`], e [`Session::config_options`] mantém a config atual.
    pub async fn open_session(&self, setup: &SessionSetup) -> Result<Session, Error> {
        let setup = setup.canonicalized();
        let process = self.process().await?;
        let _settings = self.gemini_settings(&setup).await?;
        if process.v1().is_some() {
            return self.open_v1_session(process, &setup).await;
        }
        let initial_config = accepts_initial_config(&process);
        let checkout = &setup.checkout;
        let (servers, left_out) = self.v2_servers(&process, &setup);
        let mut request = schema::NewSessionRequest::new(checkout.clone())
            .additional_directories(setup.additional.clone())
            .mcp_servers(servers)
            .meta(self.meta(&setup));
        let mut rejections = Vec::new();
        if initial_config && !setup.config.is_empty() {
            let response = process
                .request(
                    "session/options",
                    schema::SessionOptionsRequest::new(checkout.clone()),
                )
                .await?;
            let options = config::options(response.config_options);
            let desired = setup
                .config
                .iter()
                .filter_map(|(config_id, setting)| {
                    match config::validate(&options, config_id, setting) {
                        Ok(()) => Some(schema::InitialSessionConfigOption::new(
                            config_id.as_str(),
                            setting.wire(),
                        )),
                        Err(error) => {
                            rejections.push(error);
                            None
                        }
                    }
                })
                .collect();
            request = request.config_options(desired);
        }
        let owner = process.clone();
        let cwd = checkout.clone();
        let mut session = process
            .request_map("session/new", request, move |response| {
                Session::new(
                    response.session_id,
                    cwd,
                    owner,
                    None,
                    config::options(response.config_options),
                )
            })
            .await?;
        if !initial_config {
            for (config_id, setting) in &setup.config {
                if let Err(error) = session.set_config(config_id, setting.clone()).await {
                    rejections.push(error);
                }
            }
        }
        session.config_rejections = Arc::new(rejections);
        session.mcp_servers = Arc::new(carried(&setup.mcp_servers, &left_out));
        session.mcp_left_out = Arc::new(left_out);
        session.additional_directories = setup.additional.into();
        Ok(session)
    }

    /// Os servidores da sessão no formato do v2 que o processo aceita, e os que ficam de fora.
    fn v2_servers(
        &self,
        process: &Process,
        setup: &SessionSetup,
    ) -> (Vec<schema::McpServer>, Vec<crate::McpLeftOut>) {
        let lookup = Lookup {
            path: self
                .inner
                .command
                .env
                .get(std::ffi::OsStr::new("PATH"))
                .map(std::ffi::OsString::as_os_str),
            cwd: &setup.checkout,
        };
        mcp::v2(&setup.mcp_servers, Transports::of(&process.init), lookup)
    }

    /// A sessão nova no ACP v1 (H35): o `session/new` do v1, sem config inicial, e as escolhas da
    /// thread aplicadas depois, uma a uma.
    async fn open_v1_session(
        &self,
        process: Arc<Process>,
        setup: &SessionSetup,
    ) -> Result<Session, Error> {
        let (servers, left_out) = mcp::v1(&setup.mcp_servers, Transports::of(&process.init));
        let request = crate::v1::new_session(setup.checkout.clone(), servers, self.meta(setup))
            .additional_directories(setup.additional.clone());
        let owner = process.clone();
        let cwd = setup.checkout.clone();
        let mut session = process
            .request_map("session/new", request, move |response| {
                let (id, options) = crate::v1::session_opened(response);
                Session::new(id, cwd, owner, None, options)
            })
            .await?;
        let mut rejections = Vec::new();
        for (config_id, setting) in &setup.config {
            if let Err(error) = session.set_config(config_id, setting.clone()).await {
                rejections.push(error);
            }
        }
        session.config_rejections = Arc::new(rejections);
        session.mcp_servers = Arc::new(carried(&setup.mcp_servers, &left_out));
        session.mcp_left_out = Arc::new(left_out);
        session.additional_directories = setup.additional.clone().into();
        Ok(session)
    }

    /// Grava as settings da sessão no arquivo do Gemini CLI, quando o agente é ele, e segura o
    /// arquivo até a guarda sair, depois da resposta à abertura da sessão.
    async fn gemini_settings(
        &self,
        setup: &SessionSetup,
    ) -> Result<Option<tokio::sync::MutexGuard<'_, ()>>, Error> {
        match &self.inner.gemini {
            Some(file) => file.write(&setup.gemini).await.map(Some),
            None => Ok(None),
        }
    }

    /// O `_meta` da sessão: o do Claude Agent, só para ele (G10, G16).
    fn meta(&self, setup: &SessionSetup) -> Option<serde_json::Map<String, serde_json::Value>> {
        self.inner.command.claude_code.then(|| meta::session(setup))
    }

    /// Continua a sessão guardada da thread com `session/resume`, sem replay do transcript (G07),
    /// subindo o agente de novo se o processo acabou.
    ///
    /// Se o agente não tem mais a sessão, ou se ela trabalhava num checkout que não é mais o da
    /// thread, abre outra no checkout, que ainda não viu nada: o próximo prompt da thread leva o
    /// transcript inteiro. O agente do ACP v1 não retoma sessões: cada reabertura abre uma nova
    /// (H35).
    pub async fn resume_session(
        &self,
        setup: &SessionSetup,
        binding: &SessionBinding,
    ) -> Result<Session, Error> {
        let setup = setup.canonicalized();
        if meta::canonical(&binding.cwd) != setup.checkout {
            tracing::info!(
                "replacing ACP session {} whose working directory is no longer attached",
                binding.session_id
            );
            return self.open_session(&setup).await;
        }
        let process = self.process().await?;
        if process.v1().is_some() {
            return self.open_session(&setup).await;
        }
        let (servers, left_out) = self.v2_servers(&process, &setup);
        let request =
            schema::ResumeSessionRequest::new(binding.session_id.as_str(), setup.checkout.clone())
                .additional_directories(setup.additional.clone())
                .mcp_servers(servers)
                .meta(self.meta(&setup));
        let settings = self.gemini_settings(&setup).await?;
        let owner = process.clone();
        let cwd = setup.checkout.clone();
        let session_id = schema::SessionId::new(binding.session_id.as_str());
        let cursor = binding.cursor;
        let resumed = process
            .request_map("session/resume", request, move |response| {
                Session::new(
                    session_id,
                    cwd,
                    owner,
                    cursor,
                    config::options(response.config_options),
                )
            })
            .await;
        drop(settings);
        match resumed {
            Ok(mut session) => {
                session.mcp_servers = Arc::new(carried(&setup.mcp_servers, &left_out));
                session.mcp_left_out = Arc::new(left_out);
                session.additional_directories = setup.additional.into();
                Ok(session)
            }
            Err(Error::Rejected {
                code: SESSION_NOT_FOUND,
                ..
            }) => {
                tracing::info!(
                    "replacing ACP session {} that the agent no longer has",
                    binding.session_id
                );
                self.open_session(&setup).await
            }
            Err(error) => Err(error),
        }
    }

    /// As config options, como os modelos, que uma sessão nova no checkout teria, antes de
    /// haver sessão (G10). `None` quando o agente não anuncia `session.options`: as opções só
    /// aparecem com a sessão.
    pub async fn session_options(
        &self,
        checkout: &Path,
    ) -> Result<Option<Vec<ConfigOption>>, Error> {
        let process = self.process().await?;
        if !accepts_initial_config(&process) {
            return Ok(None);
        }
        let response = process
            .request(
                "session/options",
                schema::SessionOptionsRequest::new(meta::canonical(checkout)),
            )
            .await?;
        Ok(Some(config::options(response.config_options)))
    }

    /// Apaga a sessão de uma thread que foi apagada, quando o agente anuncia `session.delete`;
    /// senão, não manda nada (G07).
    pub async fn delete_session(&self, session_id: &crate::SessionId) -> Result<(), Error> {
        let process = self.process().await?;
        if session_capabilities(&process).is_none_or(|session| session.delete.is_none()) {
            return Ok(());
        }
        process
            .request(
                "session/delete",
                schema::DeleteSessionRequest::new(session_id.as_str()),
            )
            .await?;
        Ok(())
    }

    /// Por que o processo atual do agente subiu.
    pub fn start_reason(&self) -> StartReason {
        self.current().reason
    }

    /// O fim do stderr do último processo do agente, para diagnóstico.
    pub fn stderr_tail(&self) -> String {
        self.inner.stderr.text()
    }

    /// Para o processo atual e mata o grupo dele inteiro. Os turnos abertos terminam com o motivo,
    /// mantendo o parcial, e o próximo uso sobe outro processo com `reason`.
    pub(crate) fn restart(&self, reason: StartReason) {
        self.current().terminate(Ending::Restarted(reason));
    }

    /// O processo de pé, subindo outro se o atual acabou.
    pub(crate) async fn process(&self) -> Result<Arc<Process>, Error> {
        let current = self.current();
        if !current.has_ended() {
            return Ok(current);
        }
        let _starting = self.inner.starting.lock().await;
        let current = self.current();
        let Some(ending) = current.ended() else {
            return Ok(current);
        };
        let reason = ending.next_start();
        tracing::info!(?reason, "restarting the ACP agent");
        // O processo novo já sobe na versão que o anterior negociou.
        let process = Process::start(
            &self.inner.command,
            self.inner.deadlines,
            reason,
            self.inner.stderr.clone(),
            self.inner.auth.clone(),
            self.inner.installation.clone(),
            Some(current.protocol()),
        )
        .await?;
        *self
            .inner
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = process.clone();
        Ok(process)
    }

    /// O processo atual, de pé ou não.
    pub(crate) fn current(&self) -> Arc<Process> {
        self.inner
            .current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// As capabilities de sessão que o processo anunciou no `initialize`: cada processo novo traz as
/// dele.
const fn session_capabilities(process: &Process) -> Option<&schema::SessionCapabilities> {
    process.init.capabilities.session.as_ref()
}

/// Se o agente anuncia `session.options`, que traz o `session/options` e a config inicial das
/// sessões.
fn accepts_initial_config(process: &Process) -> bool {
    session_capabilities(process).is_some_and(|session| session.options.is_some())
}

/// O erro do ACP v2 para uma sessão que o agente não conhece.
const SESSION_NOT_FOUND: i32 = -32002;

/// Os nomes dos servidores da sessão que foram ao agente: os que não ficaram de fora.
fn carried(servers: &[crate::McpServer], left_out: &[crate::McpLeftOut]) -> Vec<String> {
    servers
        .iter()
        .map(crate::McpServer::name)
        .filter(|name| !left_out.iter().any(|out| out.name() == *name))
        .map(str::to_owned)
        .collect()
}
