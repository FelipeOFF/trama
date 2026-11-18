//! Agentes externos do Trama pelo ACP v2 (G01, G02).
//!
//! [`Agent::start`] sobe o processo do agente com um [`AgentCommand`] e negocia o ACP v2 no
//! `initialize`. [`Agent::new_session`] abre a sessão de uma thread no checkout montado dela, e
//! [`Session::prompt`] manda o prompt e devolve o turno num [`TurnStream`]: cada update do agente
//! chega como [`TurnEvent::External`], e o último evento é sempre um [`TurnEvent::End`],
//! concluído, cancelado ou com falha, com os blocos do turno.
//!
//! O crate é assíncrono, sobre tokio, e é biblioteca: gravar a sessão e os eventos na thread fica
//! com o runtime (M4). Os testes falam com o agente falso deste crate, o binário
//! `trama-acp-fake-agent`, que segue um roteiro (G14).

mod agent;
mod command;
mod config;
mod error;
mod meta;
mod prompt;
mod routes;
mod session;
mod setup;
mod turn;
mod updates;

pub use agent::Agent;
pub use command::{AgentCommand, EXECUTABLE_ENV, RelativeExecutable};
pub use config::ConfigSetting;
pub use error::Error;
pub use prompt::Prompt;
pub use session::Session;
pub use setup::{SessionBinding, SessionSetup};
/// O sinal de cancelamento que [`Session::prompt`] recebe.
pub use tokio_util::sync::CancellationToken;
pub use turn::{Failure, Outcome, TurnEnd, TurnEvent, TurnStream};
