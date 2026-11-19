//! As threads que já existem: o workspace de um diretório sem criar outro, a última thread do
//! checkout, a lista do workspace e o transcript.

use std::path::PathBuf;

use trama_core::{Checkout, Thread, ThreadId, ThreadMetadata, ThreadStatus, WorkspaceId};
use trama_db::{Opened, Transcript, WorkspaceAvailability};

use crate::{Runtime, RuntimeError};

/// Uma thread da lista e o status dela.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadSummary {
    pub thread: Thread,
    /// O status derivado do último turno.
    pub status: ThreadStatus,
}

impl Runtime {
    /// O workspace a que o diretório já pertence, aberto como na ação "abrir ou criar workspace";
    /// um diretório fora de todo workspace não vira um, e volta `None`.
    pub async fn existing_workspace(
        &self,
        dir: impl Into<PathBuf>,
    ) -> Result<Option<Opened>, RuntimeError> {
        let dir = dir.into();
        self.inner
            .db
            .run(move |db| match db.workspace_availability(&dir)? {
                WorkspaceAvailability::Open { .. }
                | WorkspaceAvailability::OpenEnclosing { .. } => db.open_workspace(&dir).map(Some),
                _ => Ok(None),
            })
            .await
    }

    /// A última thread do checkout: a que recebeu prompt por último, ou a mais nova sem prompt,
    /// fora as arquivadas.
    pub async fn last_thread(&self, checkout: &Checkout) -> Result<Option<Thread>, RuntimeError> {
        let (workspace, checkout) = (checkout.workspace_id, checkout.id);
        self.inner
            .db
            .run(move |db| {
                Ok(db
                    .list_threads(workspace, false)?
                    .into_iter()
                    .filter(|thread| thread.checkout_id == checkout)
                    .max_by_key(|thread| {
                        (
                            thread.last_prompted_at.unwrap_or(thread.created_at),
                            thread.created_at,
                        )
                    }))
            })
            .await
    }

    /// As threads do workspace, da mais recente para a mais antiga, com o status; as arquivadas
    /// ficam de fora (D10).
    pub async fn threads(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<ThreadSummary>, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                db.list_threads(workspace, false)?
                    .into_iter()
                    .map(|thread| {
                        let status = db.thread_status(thread.id)?;
                        Ok(ThreadSummary { thread, status })
                    })
                    .collect()
            })
            .await
    }

    /// O resumo, as keywords e os intents que o último pedido de título gravou na thread (H19);
    /// `None` antes do primeiro.
    pub async fn thread_metadata(
        &self,
        thread: ThreadId,
    ) -> Result<Option<ThreadMetadata>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.thread_metadata(thread))
            .await
    }

    /// O transcript da thread: os turnos em ordem, cada um com as suas mensagens.
    pub async fn transcript(&self, thread: ThreadId) -> Result<Transcript, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.load_transcript(thread))
            .await
    }
}
