//! O vínculo de uma thread com a sessão dela num agente externo (G07).

use std::path::PathBuf;

use super::SessionId;
use crate::TurnId;

/// O que o runtime guarda da sessão de uma thread para continuá-la depois (G07).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionBinding {
    /// O id que o agente deu à sessão.
    pub session_id: SessionId,
    /// O checkout em que a sessão trabalha.
    pub cwd: PathBuf,
    /// O último turno da thread que a sessão já viu, ou `None` quando ela ainda não viu nenhum.
    pub cursor: Option<TurnId>,
}
