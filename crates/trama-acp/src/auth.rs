//! O login da conta no agente, conduzido por ele (G11): o estado e as contas, o login por
//! terminal, o `auth/login` e o `auth/logout`.

use std::ffi::OsString;
use std::sync::{Arc, Mutex, PoisonError};

use agent_client_protocol::v2::schema;
use serde_json::Value;
use tokio::sync::watch;

use crate::process::Process;
use crate::{API_KEY_ENV, Agent, AgentCommand, Error, StartReason};

/// O estado do login no agente e as contas dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStatus {
    pub state: AuthState,
    /// As contas que o agente tem configuradas, só para mostrar.
    pub accounts: Vec<Account>,
}

impl AuthStatus {
    /// O estado antes de o agente informar qualquer coisa.
    pub const UNKNOWN: Self = Self {
        state: AuthState::Unknown,
        accounts: Vec::new(),
    };

    fn from_wire(state: schema::AuthState, accounts: Vec<schema::AuthAccount>) -> Self {
        Self {
            state: state.into(),
            accounts: accounts.into_iter().map(Account::from).collect(),
        }
    }
}

/// Se o agente abre sessões sem a pessoa entrar na conta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthState {
    /// Há credencial configurada, o que não garante que ela vale.
    Authenticated,
    /// A pessoa precisa entrar na conta.
    Unauthenticated,
    /// O agente não precisa de login.
    NotRequired,
    /// O agente não sabe dizer, ou mandou um estado que o Trama não conhece.
    Unknown,
}

impl From<schema::AuthState> for AuthState {
    fn from(state: schema::AuthState) -> Self {
        match state {
            schema::AuthState::Authenticated => Self::Authenticated,
            schema::AuthState::Unauthenticated => Self::Unauthenticated,
            schema::AuthState::NotRequired => Self::NotRequired,
            _ => Self::Unknown,
        }
    }
}

/// Uma conta ou credencial do agente, como o agente a descreve.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub label: String,
    pub description: Option<String>,
    /// Se o agente usa esta conta agora.
    pub active: Option<bool>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub organization: Option<String>,
}

impl From<schema::AuthAccount> for Account {
    fn from(account: schema::AuthAccount) -> Self {
        Self {
            label: account.label,
            description: account.description,
            active: account.active,
            name: account.name,
            email: account.email,
            organization: account.organization,
        }
    }
}

/// Um método de login que o agente anunciou no `initialize`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthMethod {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub kind: AuthMethodKind,
}

/// Quem conduz o login.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMethodKind {
    /// O agente, num processo próprio que quem chama roda num terminal
    /// ([`Agent::terminal_login`]).
    Terminal,
    /// O agente, pelo `auth/login` ([`Agent::login`]).
    Agent,
}

/// O comando do login por terminal, com o ambiente completo do agente e os extras do método.
///
/// Quem abre o terminal deve limpar o ambiente herdado antes de aplicar [`AgentCommand::env`].
/// Sair com 0 quer dizer que o login deu certo.
pub type LoginCommand = AgentCommand;

impl Agent {
    /// Os métodos de login que o agente anunciou. Os de tipo que o Trama não conhece ficam de
    /// fora.
    pub fn auth_methods(&self) -> Vec<AuthMethod> {
        self.current()
            .init
            .auth_methods
            .iter()
            .filter_map(|method| {
                let (kind, description) = match method {
                    schema::AuthMethod::Terminal(terminal) => {
                        (AuthMethodKind::Terminal, terminal.description.clone())
                    }
                    schema::AuthMethod::Agent(agent) => {
                        (AuthMethodKind::Agent, agent.description.clone())
                    }
                    _ => return None,
                };
                Some(AuthMethod {
                    id: method.method_id().0.to_string(),
                    name: method.name().to_owned(),
                    description,
                    kind,
                })
            })
            .collect()
    }

    /// Pergunta o estado do login ao agente (`auth/status`). O agente que não anuncia o
    /// `auth/status` não é perguntado: vale o último estado que ele mandou, ou
    /// [`AuthState::Unknown`].
    pub async fn auth_status(&self) -> Result<AuthStatus, Error> {
        let process = self.process().await?;
        self.auth_status_for(&process).await
    }

    async fn auth_status_for(&self, process: &Process) -> Result<AuthStatus, Error> {
        let reports = process
            .init
            .capabilities
            .auth
            .as_ref()
            .is_some_and(|auth| auth.status.is_some());
        if !reports {
            return Ok(self.inner.auth.current());
        }
        let revision = self.inner.auth.begin();
        let response = process
            .request("auth/status", schema::AuthStatusRequest::new())
            .await?;
        let status = AuthStatus::from_wire(response.state, response.accounts);
        Ok(self.inner.auth.complete(revision, status))
    }

    /// O estado do login a cada mudança: a resposta de cada [`Agent::auth_status`] e cada
    /// `auth/status_update` do agente.
    pub fn auth_updates(&self) -> watch::Receiver<AuthStatus> {
        self.inner.auth.subscribe()
    }

    /// O comando do login por terminal do método `method`, para quem chama rodar num terminal.
    /// Quando ele termina, [`Agent::restart_after_login`] faz o agente ler a credencial nova.
    pub fn terminal_login(&self, method: &str) -> Result<LoginCommand, Error> {
        match Self::auth_method(&self.current(), method)? {
            schema::AuthMethod::Terminal(terminal) => {
                let command = &self.inner.command;
                let mut login = command.clone();
                login.args.extend(terminal.args.iter().map(OsString::from));
                login.env.extend(
                    terminal
                        .env
                        .iter()
                        .map(|var| (OsString::from(&var.name), OsString::from(&var.value))),
                );
                login.env.remove(std::ffi::OsStr::new(API_KEY_ENV));
                Ok(login)
            }
            _ => Err(Error::AgentLogin {
                method: method.to_owned(),
            }),
        }
    }

    /// Reinicia o agente para ele ler a credencial do login por terminal, e pergunta o estado do
    /// login a ele. Como todo reinício, encerra os turnos abertos com o motivo (G06, G11).
    pub async fn restart_after_login(&self) -> Result<AuthStatus, Error> {
        self.restart(StartReason::SignIn);
        self.auth_status().await
    }

    /// Entra na conta pelo método `method`, que o próprio agente conduz (`auth/login`), e
    /// pergunta o estado de novo. Um método de terminal é recusado sem nada ir ao agente.
    pub async fn login(&self, method: &str) -> Result<AuthStatus, Error> {
        let process = self.process().await?;
        let id = match Self::auth_method(&process, method)? {
            schema::AuthMethod::Terminal(_) => {
                return Err(Error::TerminalLogin {
                    method: method.to_owned(),
                });
            }
            other => other.method_id().clone(),
        };
        process
            .request("auth/login", schema::LoginAuthRequest::new(id))
            .await?;
        self.auth_status_for(&process).await
    }

    /// Se o agente permite sair da conta: só o do ACP v2 que anunciou métodos de login atende o
    /// `auth/logout`.
    pub fn can_sign_out(&self) -> bool {
        let process = self.current();
        process.require_v2("auth/logout").is_ok() && !process.init.auth_methods.is_empty()
    }

    /// Sai da conta (`auth/logout`) e pergunta o estado de novo. Sem [`Agent::can_sign_out`], é
    /// recusado sem nada ir ao agente.
    pub async fn logout(&self) -> Result<AuthStatus, Error> {
        let process = self.process().await?;
        if process.require_v2("auth/logout").is_err() || process.init.auth_methods.is_empty() {
            return Err(Error::SignOutUnavailable);
        }
        process
            .request("auth/logout", schema::LogoutAuthRequest::new())
            .await?;
        self.auth_status_for(&process).await
    }

    fn auth_method(process: &Process, method: &str) -> Result<schema::AuthMethod, Error> {
        process
            .init
            .auth_methods
            .iter()
            .find(|candidate| &*candidate.method_id().0 == method)
            .cloned()
            .ok_or_else(|| Error::UnknownAuthMethod {
                method: method.to_owned(),
            })
    }
}

/// Ordena consultas e notificações para uma resposta atrasada não restaurar estado antigo.
#[derive(Debug, Clone)]
pub struct AuthUpdates {
    sender: watch::Sender<AuthStatus>,
    revision: Arc<Mutex<u64>>,
}

impl AuthUpdates {
    pub(crate) fn new() -> Self {
        Self {
            sender: watch::Sender::new(AuthStatus::UNKNOWN),
            revision: Arc::new(Mutex::new(0)),
        }
    }

    fn begin(&self) -> u64 {
        let mut revision = self.revision.lock().unwrap_or_else(PoisonError::into_inner);
        *revision += 1;
        *revision
    }

    fn current(&self) -> AuthStatus {
        self.sender.borrow().clone()
    }

    fn subscribe(&self) -> watch::Receiver<AuthStatus> {
        self.sender.subscribe()
    }

    fn complete(&self, expected: u64, status: AuthStatus) -> AuthStatus {
        let mut revision = self.revision.lock().unwrap_or_else(PoisonError::into_inner);
        if *revision == expected {
            *revision += 1;
            self.sender.send_replace(status);
        }
        let current = self.current();
        drop(revision);
        current
    }

    /// Notificação malformada não muda a sequência nem o estado do login.
    pub(crate) fn notify(&self, params: Value) {
        match serde_json::from_value::<schema::AuthStatusUpdateNotification>(params) {
            Ok(update) => {
                let mut revision = self.revision.lock().unwrap_or_else(PoisonError::into_inner);
                *revision += 1;
                self.sender
                    .send_replace(AuthStatus::from_wire(update.state, update.accounts));
                drop(revision);
            }
            Err(error) => tracing::warn!("ignored a malformed ACP auth status update: {error}"),
        }
    }
}

#[cfg(test)]
#[path = "auth_tests.rs"]
mod tests;
