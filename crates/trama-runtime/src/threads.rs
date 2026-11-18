//! As threads que já existem: o workspace de um diretório sem criar outro, a última thread do
//! checkout, a lista do workspace e o transcript.

use std::collections::HashMap;
use std::path::PathBuf;

use trama_core::{Checkout, Thread, ThreadId, ThreadStatus, WorkspaceId};
use trama_db::{Db, DbError, Opened, Transcript, WorkspaceAvailability};

use crate::{Runtime, RuntimeError};

/// Uma thread da lista e o status dela.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadSummary {
    pub thread: Thread,
    /// O status derivado do último turno.
    pub status: ThreadStatus,
    /// A thread mãe, se esta é a thread filha de um subagente (H11).
    pub parent: Option<ThreadId>,
}

/// Uma thread e as filhas dela, cada uma com as suas, das mais antigas para as mais novas (H11).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadTree {
    pub summary: ThreadSummary,
    pub children: Vec<Self>,
}

/// A mãe de cada thread filha do workspace.
fn parents(db: &Db, workspace: WorkspaceId) -> Result<HashMap<ThreadId, ThreadId>, DbError> {
    Ok(db
        .child_links(workspace)?
        .into_iter()
        .map(|link| (link.thread_id, link.parent_id))
        .collect())
}

fn summary(
    db: &Db,
    thread: Thread,
    parents: &HashMap<ThreadId, ThreadId>,
) -> Result<ThreadSummary, DbError> {
    Ok(ThreadSummary {
        status: db.thread_status(thread.id)?,
        parent: parents.get(&thread.id).copied(),
        thread,
    })
}

/// A árvore a partir de `thread`, com as filhas na ordem das ligações.
fn tree(
    db: &Db,
    thread: ThreadId,
    parents: &HashMap<ThreadId, ThreadId>,
    order: &[ThreadId],
) -> Result<ThreadTree, DbError> {
    let children = order
        .iter()
        .filter(|child| parents.get(child) == Some(&thread))
        .map(|child| tree(db, *child, parents, order))
        .collect::<Result<_, _>>()?;
    Ok(ThreadTree {
        summary: summary(db, db.thread(thread)?, parents)?,
        children,
    })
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
                let parents = parents(db, workspace)?;
                db.list_threads(workspace, false)?
                    .into_iter()
                    .map(|thread| summary(db, thread, &parents))
                    .collect()
            })
            .await
    }

    /// A árvore de threads mãe e filhas em que a thread está (H11), a partir da thread que não é
    /// filha de nenhuma.
    pub async fn thread_tree(&self, thread: ThreadId) -> Result<ThreadTree, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let workspace = db.thread(thread)?.workspace_id;
                let links = db.child_links(workspace)?;
                let order: Vec<ThreadId> = links.iter().map(|link| link.thread_id).collect();
                let parents: HashMap<ThreadId, ThreadId> = links
                    .into_iter()
                    .map(|link| (link.thread_id, link.parent_id))
                    .collect();
                let mut root = thread;
                while let Some(parent) = parents.get(&root) {
                    root = *parent;
                }
                tree(db, root, &parents, &order)
            })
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
