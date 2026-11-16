//! Threads e a versão de mutação delas.

use crate::{CheckoutId, ThreadId, Timestamp, WorkspaceId};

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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_thread_starts_at_version_zero_and_each_mutation_adds_one() {
        let version = MutationVersion::INITIAL;
        assert_eq!(version.get(), 0);
        assert_eq!(version.next().next(), MutationVersion::new(2));
    }
}
