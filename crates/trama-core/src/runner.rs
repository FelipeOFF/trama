//! Runners: quem executa os turnos.

use crate::{RunnerId, Timestamp};

/// O tipo de runner. Na fase 1 só existe o runner local.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RunnerKind {
    /// O runner desta máquina.
    Local,
}

/// Quem executa os turnos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Runner {
    /// Id do runner.
    pub id: RunnerId,
    /// O tipo de runner.
    pub kind: RunnerKind,
    /// Nome exibido.
    pub name: String,
    /// Quando o runner foi criado.
    pub created_at: Timestamp,
}
