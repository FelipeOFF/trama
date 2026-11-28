//! Threads e a versão de mutação delas.

use crate::external::SessionId;
use crate::{CheckoutId, ThreadId, Timestamp, TurnState, WorkspaceId};

/// Contador de mutações de uma thread.
///
/// Sobe a cada mutação persistida da thread, dos seus turnos e das suas mensagens. Uma escrita
/// declara a versão que leu, e o banco recusa a escrita se a versão atual for outra.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct MutationVersion(u64);

impl MutationVersion {
    /// A versão de uma thread recém-criada.
    pub const INITIAL: Self = Self(0);

    /// A versão a partir do valor gravado.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// O valor gravado.
    pub const fn get(self) -> u64 {
        self.0
    }

    /// A versão seguinte, depois de uma mutação.
    #[must_use]
    pub const fn next(self) -> Self {
        Self(self.0 + 1)
    }
}

/// Uma conversa persistente em que um agente trabalha num checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: ThreadId,
    /// O workspace a que a thread pertence.
    pub workspace_id: WorkspaceId,
    /// O checkout onde a thread trabalha.
    pub checkout_id: CheckoutId,
    pub title: Option<String>,
    /// Se a thread está arquivada; arquivada, ela some da lista padrão.
    pub archived: bool,
    pub mutation_version: MutationVersion,
    pub created_at: Timestamp,
    /// A última mutação persistida.
    pub updated_at: Timestamp,
    /// O último prompt enviado; nunca volta no tempo.
    pub last_prompted_at: Option<Timestamp>,
}

/// A ligação de uma thread filha à thread mãe (H11): o subagente do agente externo que trabalha
/// na filha, pela sessão que o agente deu a ele.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ChildLink {
    /// A thread filha.
    pub thread_id: ThreadId,
    /// A thread mãe: a do turno que abriu o subagente, ou a de outro subagente.
    pub parent_id: ThreadId,
    /// A sessão do subagente no agente externo.
    pub session_id: SessionId,
}

/// O que o pedido em paralelo a cada envio gera para a pessoa achar a thread depois (H19), além
/// do título, que fica na própria thread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ThreadMetadata {
    /// A thread em poucas frases.
    pub summary: String,
    /// As palavras que levam à thread numa busca.
    pub keywords: Vec<String>,
    /// O que a pessoa quer conseguir na thread.
    pub intents: Vec<String>,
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
    pub const fn derive(last: Option<&TurnState>) -> Self {
        match last {
            Some(state) if state.is_open() => Self::Running,
            Some(TurnState::Failed { .. }) => Self::Failed,
            _ => Self::Idle,
        }
    }
}

/// How the last merge of the thread's checkout ended, as the sidebar shows it until the person
/// clears it ("Clear Merge Indicators", L32).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MergeIndicator {
    /// Every piece of the copy reached the original folder ("Merged Changes").
    Merged,
    /// A piece stopped on a conflict, on uncommitted changes or on a failure ("Failed to Merge
    /// Changes").
    Failed,
}

impl MergeIndicator {
    /// The name the database keeps.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Merged => "merged",
            Self::Failed => "failed",
        }
    }

    /// The indicator of the name the database keeps.
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "merged" => Some(Self::Merged),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "thread_tests.rs"]
mod tests;
