//! Threads e a versão de mutação delas.

use crate::{CheckoutId, ThreadId, Timestamp, TurnState, WorkspaceId};

/// Contador de mutações de uma thread.
///
/// Sobe a cada mutação persistida da thread, dos seus turnos e das suas mensagens. Uma escrita
/// declara a versão que leu, e o banco recusa a escrita se a versão atual for outra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MutationVersion(u64);

impl MutationVersion {
    /// A versão de uma thread recém-criada.
    pub const INITIAL: MutationVersion = MutationVersion(0);

    /// A versão a partir do valor gravado.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// O valor gravado.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// A versão seguinte, depois de uma mutação.
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Uma conversa persistente em que um agente trabalha num checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    /// Id da thread.
    pub id: ThreadId,
    /// O workspace a que a thread pertence.
    pub workspace_id: WorkspaceId,
    /// O checkout onde a thread trabalha.
    pub checkout_id: CheckoutId,
    /// Título opcional.
    pub title: Option<String>,
    /// Se a thread está arquivada; arquivada, ela some da lista padrão.
    pub archived: bool,
    /// A versão de mutação atual.
    pub mutation_version: MutationVersion,
    /// Quando a thread foi criada.
    pub created_at: Timestamp,
    /// A última mutação persistida.
    pub updated_at: Timestamp,
    /// O último prompt enviado; nunca volta no tempo.
    pub last_prompted_at: Option<Timestamp>,
}

/// O status de uma thread, derivado dos seus turnos e nunca gravado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ThreadStatus {
    /// Sem turno aberto, e o último turno não falhou.
    Idle,
    /// Com um turno aberto.
    Running,
    /// O último turno terminou em `failed`.
    Failed,
}

impl ThreadStatus {
    /// O status a partir do estado do último turno da thread, se houver.
    pub fn derive(last: Option<&TurnState>) -> Self {
        match last {
            Some(state) if state.is_open() => ThreadStatus::Running,
            Some(TurnState::Failed { .. }) => ThreadStatus::Failed,
            _ => ThreadStatus::Idle,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{FailureCategory, StopReason};

    #[test]
    fn the_status_is_derived_from_the_last_turn() {
        let resume_at = Timestamp::from_millis(1);
        assert_eq!(ThreadStatus::derive(None), ThreadStatus::Idle);
        for open in [
            TurnState::Pending,
            TurnState::Streaming,
            TurnState::Waiting { resume_at },
        ] {
            assert_eq!(ThreadStatus::derive(Some(&open)), ThreadStatus::Running);
        }
        let failed = TurnState::Failed {
            category: FailureCategory::Auth,
            message: "chave inválida".to_owned(),
            resume_at: None,
        };
        assert_eq!(ThreadStatus::derive(Some(&failed)), ThreadStatus::Failed);
        let completed = TurnState::Completed {
            stop: StopReason::EndTurn,
        };
        assert_eq!(ThreadStatus::derive(Some(&completed)), ThreadStatus::Idle);
        assert_eq!(
            ThreadStatus::derive(Some(&TurnState::Cancelled)),
            ThreadStatus::Idle
        );
    }

    #[test]
    fn a_new_thread_starts_at_version_zero_and_each_mutation_adds_one() {
        let version = MutationVersion::INITIAL;
        assert_eq!(version.get(), 0);
        assert_eq!(version.next().next(), MutationVersion::new(2));
    }
}
