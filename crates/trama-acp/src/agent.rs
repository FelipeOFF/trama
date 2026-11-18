//! O agente: um processo compartilhado entre as threads, que sobe de novo quando acaba (G06).

use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use agent_client_protocol::v2::schema;
use tokio::sync::watch;
use trama_core::ThreadId;
use trama_core::external::ConfigOption;

use crate::auth::AuthStatus;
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
        Deadlines {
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
pub(crate) struct Inner {
    /// O comando que sobe cada processo, também para o login por terminal.
    pub(crate) command: AgentCommand,
    deadlines: Deadlines,
    /// Um processo sobe por vez: quem chega enquanto ele sobe espera e usa o mesmo.
    starting: tokio::sync::Mutex<()>,
    current: Mutex<Arc<Process>>,
    /// O fim do stderr do último processo, mesmo de um que não chegou a negociar o ACP.
    stderr: Arc<StderrTail>,
    /// O último estado do login que o agente informou (G11), de um processo ao outro.
    pub(crate) auth: watch::Sender<AuthStatus>,
}

impl Agent {
    /// Sobe o processo do agente e negocia o ACP v2 no `initialize` (G01), com os prazos
    /// padrão de cancelamento.
    ///
    /// Precisa ser chamado dentro de um runtime tokio: a conexão roda numa task própria.
    pub async fn start(command: AgentCommand) -> Result<Agent, Error> {
        Agent::start_with(command, Deadlines::default()).await
    }

    /// Como [`Agent::start`], com outros prazos de cancelamento.
    pub async fn start_with(command: AgentCommand, deadlines: Deadlines) -> Result<Agent, Error> {
        let stderr = Arc::new(StderrTail::default());
        let auth = watch::Sender::new(AuthStatus::UNKNOWN);
        let process = Process::start(
            &command,
            deadlines,
            StartReason::FirstUse,
            stderr.clone(),
            auth.clone(),
        )
        .await?;
        Ok(Agent {
            inner: Arc::new(Inner {
                command,
                deadlines,
                starting: tokio::sync::Mutex::new(()),
                current: Mutex::new(process),
                stderr,
                auth,
            }),
        })
    }

    /// A versão que o processo atual do agente informou no `initialize`.
    pub fn version(&self) -> String {
        self.current().init.info.version.clone()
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
    /// A config vai no `session/new` quando o agente aceita config inicial, e o agente ignora o
    /// valor que não cabe. Senão, cada opção vai por `session/set_config_option` depois de a
    /// sessão abrir, e a que a sessão não aceita fica como estava, com log. Nos dois casos,
    /// [`Session::config_options`] diz com que valores a sessão ficou.
    pub async fn open_session(&self, setup: &SessionSetup) -> Result<Session, Error> {
        let setup = setup.canonicalized();
        let process = self.process().await?;
        let initial_config = accepts_initial_config(&process);
        let checkout = &setup.checkout;
        let mut request =
            schema::NewSessionRequest::new(checkout.clone()).meta(meta::session(&setup));
        if initial_config {
            request = request.config_options(
                setup
                    .config
                    .iter()
                    .map(|(config_id, setting)| {
                        schema::InitialSessionConfigOption::new(config_id.as_str(), setting.wire())
                    })
                    .collect(),
            );
        }
        let response = process
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|error| Error::from_acp("session/new", error))?;
        let session = Session::new(
            response.session_id,
            checkout.clone(),
            process,
            None,
            config::options(response.config_options),
        );
        if !initial_config {
            for (config_id, setting) in &setup.config {
                if let Err(error) = session.set_config(config_id, setting.clone()).await {
                    tracing::warn!("kept the current {config_id} of the new ACP session: {error}");
                }
            }
        }
        Ok(session)
    }

    /// Continua a sessão guardada da thread com `session/resume`, sem replay do histórico (G07),
    /// subindo o agente de novo se o processo acabou.
    ///
    /// Se o agente não tem mais a sessão, ou se ela trabalhava num checkout que não é mais o da
    /// thread, abre outra no checkout, que ainda não viu nada: o próximo prompt da thread leva o
    /// transcript inteiro.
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
        let request =
            schema::ResumeSessionRequest::new(binding.session_id.clone(), setup.checkout.clone())
                .meta(meta::session(&setup));
        let resumed = process.connection.send_request(request).block_task().await;
        match resumed {
            Ok(response) => Ok(Session::new(
                schema::SessionId::new(binding.session_id.as_str()),
                setup.checkout.clone(),
                process,
                binding.cursor,
                config::options(response.config_options),
            )),
            Err(error) if error.code.value() == SESSION_NOT_FOUND => {
                tracing::info!(
                    "replacing ACP session {} that the agent no longer has",
                    binding.session_id
                );
                self.open_session(&setup).await
            }
            Err(error) => Err(Error::from_acp("session/resume", error)),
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
            .connection
            .send_request(schema::SessionOptionsRequest::new(checkout.to_path_buf()))
            .block_task()
            .await
            .map_err(|error| Error::from_acp("session/options", error))?;
        Ok(Some(config::options(response.config_options)))
    }

    /// Apaga a sessão de uma thread que foi apagada, quando o agente anuncia `session.delete`;
    /// senão, não manda nada (G07).
    pub async fn delete_session(&self, session_id: &str) -> Result<(), Error> {
        let process = self.process().await?;
        if session_capabilities(&process).is_none_or(|session| session.delete.is_none()) {
            return Ok(());
        }
        process
            .connection
            .send_request(schema::DeleteSessionRequest::new(session_id))
            .block_task()
            .await
            .map_err(|error| Error::from_acp("session/delete", error))?;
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
        let process = Process::start(
            &self.inner.command,
            self.inner.deadlines,
            reason,
            self.inner.stderr.clone(),
            self.inner.auth.clone(),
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
fn session_capabilities(process: &Process) -> Option<&schema::SessionCapabilities> {
    process.init.capabilities.session.as_ref()
}

/// Se o agente anuncia `session.options`, que traz o `session/options` e a config inicial das
/// sessões.
fn accepts_initial_config(process: &Process) -> bool {
    session_capabilities(process).is_some_and(|session| session.options.is_some())
}

/// O erro do ACP v2 para uma sessão que o agente não conhece.
const SESSION_NOT_FOUND: i32 = -32002;
