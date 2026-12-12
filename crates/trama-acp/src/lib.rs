//! Agentes externos do Trama pelo ACP v2 e pelo v1 (G01, G02, H35).
//!
//! [`Agent::start`] sobe o processo do agente com um [`AgentCommand`] e negocia o ACP no
//! `initialize`: o Trama oferece o v2 e aceita o v1 quando o agente responde com ele, falando o v1
//! com um processo novo ([`Protocol`]). O que só existe no v2 degrada sem erro no v1, como o
//! módulo `v1` descreve. O processo é um só por agente, compartilhado entre as threads, num grupo de
//! processos próprio e com o ambiente do comando, em geral o do login shell da pessoa
//! ([`login_shell_environment`]), sem a chave de API da Anthropic. Quando ele acaba, o próximo
//! uso sobe outro, com o motivo em [`StartReason`] (G06).
//!
//! [`Agent::new_session`] abre a sessão de uma thread no checkout montado dela, e
//! [`Session::prompt`] manda o prompt e devolve o turno num [`TurnStream`]: cada update do agente
//! chega como [`TurnEvent::External`], e o último evento é sempre um [`TurnEvent::End`],
//! concluído, cancelado ou com falha, com os blocos do turno (G08).
//!
//! No meio do turno, o agente pede permissão ([`TurnEvent::Permission`]) e faz perguntas
//! ([`TurnEvent::Elicitation`]); quem chama responde pelo [`Replies`] de
//! [`TurnStream::replies`]. O que acontece num subagente chega como [`TurnEvent::Child`], e a
//! [`Session`] para um terminal, uma tool call ou um subagente do agente.
//!
//! O [`install::Installer`] instala e atualiza o Claude Agent, e a [`install::Installation`] dele
//! sobe o agente (G05). O login da conta é do próprio agente: [`Agent::auth_status`] dá o estado,
//! e [`Agent::terminal_login`] entrega o comando que quem chama roda num terminal (G11).
//!
//! O crate é assíncrono, sobre tokio, e é biblioteca: gravar a sessão e os eventos na thread fica
//! com o runtime (M4). Os testes falam com o agente falso deste crate, o binário
//! `trama-acp-fake-agent`, que segue um roteiro (G14).

mod agent;
mod auth;
mod command;
mod config;
pub mod elicitation_form;
mod error;
mod gemini;
pub mod install;
mod mcp;
mod meta;
mod notifications;
mod process;
mod prompt;
mod requests;
mod routes;
mod session;
mod session_events;
mod setup;
mod shell;
mod turn;
mod updates;
mod usage;
mod v1;

pub use agent::{Agent, Deadlines};
pub use auth::{Account, AuthMethod, AuthMethodKind, AuthState, AuthStatus, LoginCommand};
pub use command::{
    API_KEY_ENV, AgentCommand, EXECUTABLE_ENV, GEMINI_SETTINGS_ENV, RelativeExecutable,
};
pub use config::ConfigSetting;
pub use error::Error;
pub use gemini::GeminiOverlay;
pub use mcp::{McpLeftOut, McpServer};
pub use meta::ClaudeOverlay;
pub use process::{Protocol, StartReason};
pub use prompt::{Prompt, ResourceLink};
pub use requests::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, PermissionAnswer, PermissionKind,
    PermissionOption, PermissionRequest, PermissionSubject, Replies, ReplyError, RequestId,
};
pub use routes::Refusal as PromptRefusal;
pub use session::Session;
pub use session_events::{SessionEvent, SessionEvents};
pub use setup::{SessionBinding, SessionSetup};
pub use shell::{
    DEFAULT_LOGIN_SHELL_TIMEOUT, login_shell_environment, login_shell_environment_within,
    user_shell,
};
/// O sinal de cancelamento que [`Session::prompt`] recebe.
pub use tokio_util::sync::CancellationToken;
pub use turn::{Failure, Outcome, TurnEnd, TurnEvent, TurnStream};

pub use trama_core::external::{SessionId, TerminalId, ToolCallId};
