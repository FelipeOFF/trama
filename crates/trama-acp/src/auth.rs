//! O login da conta no agente, conduzido por ele (G11): o estado e as contas, o login por
//! terminal, o `auth/login` e o `auth/logout`.

use std::ffi::OsString;
use std::path::PathBuf;

use agent_client_protocol::v2::schema;
use serde_json::Value;
use tokio::sync::watch;

use crate::{Agent, Error};

/// O método da notificação com que o agente avisa que o estado do login mudou.
pub(crate) const STATUS_UPDATE: &str = "auth/status_update";

/// O estado do login no agente e as contas dele.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthStatus {
    pub state: AuthState,
    /// As contas que o agente tem configuradas, só para mostrar.
    pub accounts: Vec<Account>,
}

impl AuthStatus {
    /// O estado antes de o agente informar qualquer coisa.
    pub const UNKNOWN: AuthStatus = AuthStatus {
        state: AuthState::Unknown,
        accounts: Vec::new(),
    };

    fn from_wire(state: schema::AuthState, accounts: Vec<schema::AuthAccount>) -> Self {
        AuthStatus {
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
            schema::AuthState::Authenticated => AuthState::Authenticated,
            schema::AuthState::Unauthenticated => AuthState::Unauthenticated,
            schema::AuthState::NotRequired => AuthState::NotRequired,
            _ => AuthState::Unknown,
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
        Account {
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

/// O comando do login por terminal: o programa do agente com os argumentos e o ambiente do
/// método. Sair com 0 quer dizer que o login deu certo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    /// As variáveis que o método pede, por cima do ambiente com que o agente sobe.
    pub env: Vec<(String, String)>,
}

impl Agent {
    /// Os métodos de login que o agente anunciou. Os de tipo que o Trama não conhece ficam de
    /// fora.
    pub fn auth_methods(&self) -> Vec<AuthMethod> {
        self.init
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
        let reports = self
            .init
            .capabilities
            .auth
            .as_ref()
            .is_some_and(|auth| auth.status.is_some());
        if !reports {
            return Ok(self.shared.auth.borrow().clone());
        }
        let response = self
            .shared
            .connection
            .send_request(schema::AuthStatusRequest::new())
            .block_task()
            .await
            .map_err(|error| Error::from_acp("auth/status", error))?;
        let status = AuthStatus::from_wire(response.state, response.accounts);
        self.shared.auth.send_replace(status.clone());
        Ok(status)
    }

    /// O estado do login a cada mudança: a resposta de cada [`Agent::auth_status`] e cada
    /// `auth/status_update` do agente.
    pub fn auth_updates(&self) -> watch::Receiver<AuthStatus> {
        self.shared.auth.subscribe()
    }

    /// O comando do login por terminal do método `method`, para quem chama rodar num terminal.
    /// Quando ele termina, [`Agent::restart_after_login`] faz o agente ler a credencial nova.
    pub fn terminal_login(&self, method: &str) -> Result<LoginCommand, Error> {
        match self.auth_method(method)? {
            schema::AuthMethod::Terminal(terminal) => {
                let command = &self.shared.command;
                Ok(LoginCommand {
                    program: command.program.clone(),
                    args: command
                        .args
                        .iter()
                        .cloned()
                        .chain(terminal.args.iter().map(OsString::from))
                        .collect(),
                    env: terminal
                        .env
                        .iter()
                        .map(|var| (var.name.clone(), var.value.clone()))
                        .collect(),
                })
            }
            _ => Err(Error::AgentLogin {
                method: method.to_owned(),
            }),
        }
    }

    /// Sobe o agente de novo, com o mesmo comando, para ele ler a credencial do login por
    /// terminal, e pergunta o estado do login a ele. O processo antigo morre quando o último
    /// clone dele e das sessões dele sai de cena.
    pub async fn restart_after_login(&self) -> Result<(Agent, AuthStatus), Error> {
        tracing::info!("restarting the ACP agent to pick up a new sign-in");
        let agent = Agent::start(self.shared.command.clone()).await?;
        let status = agent.auth_status().await?;
        Ok((agent, status))
    }

    /// Entra na conta pelo método `method`, que o próprio agente conduz (`auth/login`), e
    /// pergunta o estado de novo. Um método de terminal é recusado sem nada ir ao agente.
    pub async fn login(&self, method: &str) -> Result<AuthStatus, Error> {
        let id = match self.auth_method(method)? {
            schema::AuthMethod::Terminal(_) => {
                return Err(Error::TerminalLogin {
                    method: method.to_owned(),
                });
            }
            other => other.method_id().clone(),
        };
        self.shared
            .connection
            .send_request(schema::LoginAuthRequest::new(id))
            .block_task()
            .await
            .map_err(|error| Error::from_acp("auth/login", error))?;
        self.auth_status().await
    }

    /// Se o agente permite sair da conta: só o que anunciou métodos de login atende o
    /// `auth/logout`.
    pub fn can_sign_out(&self) -> bool {
        !self.init.auth_methods.is_empty()
    }

    /// Sai da conta (`auth/logout`) e pergunta o estado de novo. Sem [`Agent::can_sign_out`], é
    /// recusado sem nada ir ao agente.
    pub async fn logout(&self) -> Result<AuthStatus, Error> {
        if !self.can_sign_out() {
            return Err(Error::SignOutUnavailable);
        }
        self.shared
            .connection
            .send_request(schema::LogoutAuthRequest::new())
            .block_task()
            .await
            .map_err(|error| Error::from_acp("auth/logout", error))?;
        self.auth_status().await
    }

    fn auth_method(&self, method: &str) -> Result<&schema::AuthMethod, Error> {
        self.init
            .auth_methods
            .iter()
            .find(|candidate| &*candidate.method_id().0 == method)
            .ok_or_else(|| Error::UnknownAuthMethod {
                method: method.to_owned(),
            })
    }
}

/// Guarda o estado de um `auth/status_update`. Notificação malformada é ignorada.
pub(crate) fn deliver(auth: &watch::Sender<AuthStatus>, params: Value) {
    match serde_json::from_value::<schema::AuthStatusUpdateNotification>(params) {
        Ok(update) => {
            auth.send_replace(AuthStatus::from_wire(update.state, update.accounts));
        }
        Err(error) => tracing::warn!("ignored a malformed ACP auth status update: {error}"),
    }
}
