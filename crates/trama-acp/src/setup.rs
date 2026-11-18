//! O que a thread pede ao abrir a sessão dela e o que o runtime guarda para continuá-la (G07).

use std::path::PathBuf;

use trama_core::{ThreadId, TurnId};

/// A sessão que uma thread pede ao agente: de quem é e em que checkout ela trabalha.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionSetup {
    pub(crate) thread: ThreadId,
    pub(crate) checkout: PathBuf,
}

impl SessionSetup {
    /// A sessão da thread no checkout montado dela.
    pub fn new(thread: ThreadId, checkout: impl Into<PathBuf>) -> Self {
        SessionSetup {
            thread,
            checkout: checkout.into(),
        }
    }
}

/// O que o runtime guarda da sessão de uma thread para continuá-la depois (G07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    /// O id que o agente deu à sessão.
    pub session_id: String,
    /// O checkout em que a sessão trabalha.
    pub cwd: PathBuf,
    /// O último turno da thread que a sessão já viu, ou `None` quando ela ainda não viu nenhum.
    pub cursor: Option<TurnId>,
}
