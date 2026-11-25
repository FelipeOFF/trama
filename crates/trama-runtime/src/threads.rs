//! As threads que já existem: o workspace de um diretório sem criar outro, a última thread do
//! checkout, a lista do workspace, o transcript e a remoção da thread.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use trama_core::{
    Checkout, QueuedMessage, Thread, ThreadId, ThreadMetadata, ThreadStatus, Workspace, WorkspaceId,
};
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

/// One workspace and its visible threads in sidebar order.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct WorkspaceThreads {
    pub workspace: Workspace,
    pub threads: Vec<ThreadSummary>,
}

fn sidebar_order(threads: Vec<ThreadSummary>) -> Vec<ThreadSummary> {
    let shown: HashSet<_> = threads.iter().map(|summary| summary.thread.id).collect();
    let mut roots = Vec::new();
    let mut children: HashMap<ThreadId, Vec<ThreadSummary>> = HashMap::new();
    for thread in threads {
        if let Some(parent) = thread.parent.filter(|parent| shown.contains(parent)) {
            children.entry(parent).or_default().push(thread);
        } else {
            roots.push(thread);
        }
    }
    roots.reverse();
    let mut ordered = Vec::with_capacity(shown.len());
    while let Some(thread) = roots.pop() {
        if let Some(children) = children.remove(&thread.thread.id) {
            roots.extend(children);
        }
        ordered.push(thread);
    }
    ordered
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

/// A thread e, abaixo dela, as filhas da lista, das mais antigas para as mais novas, cada uma com
/// as suas. A lista vem da mais nova para a mais antiga.
fn descend(
    db: &Db,
    thread: Thread,
    children: &[Thread],
    parents: &HashMap<ThreadId, ThreadId>,
    ordered: &mut Vec<ThreadSummary>,
) -> Result<(), DbError> {
    let id = thread.id;
    ordered.push(summary(db, thread, parents)?);
    for child in children
        .iter()
        .rev()
        .filter(|child| parents.get(&child.id) == Some(&id))
    {
        descend(db, child.clone(), children, parents, ordered)?;
    }
    Ok(())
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
    /// Lists the workspaces and their visible threads from one database snapshot. Workspaces
    /// and top-level threads appear newest first, with children oldest first below each parent.
    pub async fn workspace_threads(&self) -> Result<Vec<WorkspaceThreads>, RuntimeError> {
        let (workspaces, threads) = self.inner.db.run(|db| db.instance_threads()).await?;
        let mut by_workspace: HashMap<WorkspaceId, Vec<ThreadSummary>> = HashMap::new();
        for (thread, parent, status) in threads {
            by_workspace
                .entry(thread.workspace_id)
                .or_default()
                .push(ThreadSummary {
                    thread,
                    status,
                    parent,
                });
        }
        Ok(workspaces
            .into_iter()
            .map(|workspace| {
                let threads = sidebar_order(by_workspace.remove(&workspace.id).unwrap_or_default());
                WorkspaceThreads { workspace, threads }
            })
            .collect())
    }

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
    /// fora as arquivadas e as filhas dos subagentes (H11). Uma thread isolada conta no checkout
    /// de origem dela, para o `--continue` achá-la a partir da pasta original (K14).
    pub async fn last_thread(&self, checkout: &Checkout) -> Result<Option<Thread>, RuntimeError> {
        let (workspace, checkout) = (checkout.workspace_id, checkout.id);
        self.inner
            .db
            .run(move |db| {
                let parents = parents(db, workspace)?;
                let origins = db.isolation_origins()?;
                Ok(db
                    .list_threads(workspace, false)?
                    .into_iter()
                    .filter(|thread| {
                        let here = thread.checkout_id == checkout
                            || origins.get(&thread.id) == Some(&checkout);
                        here && !parents.contains_key(&thread.id)
                    })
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
    /// ficam de fora (D10). Cada thread filha vem logo abaixo da mãe, depois das irmãs mais
    /// antigas (H11); a filha cuja mãe ficou de fora vem no lugar dela na lista.
    pub async fn threads(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<ThreadSummary>, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let parents = parents(db, workspace)?;
                let listed = db.list_threads(workspace, false)?;
                let shown: HashSet<ThreadId> = listed.iter().map(|thread| thread.id).collect();
                let (tops, children): (Vec<Thread>, Vec<Thread>) =
                    listed.into_iter().partition(|thread| {
                        parents
                            .get(&thread.id)
                            .is_none_or(|parent| !shown.contains(parent))
                    });
                let mut ordered = Vec::with_capacity(tops.len() + children.len());
                for top in tops {
                    descend(db, top, &children, &parents, &mut ordered)?;
                }
                Ok(ordered)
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

    /// The checkout the thread works in.
    pub async fn thread_checkout(&self, thread: ThreadId) -> Result<Checkout, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.checkout(db.thread(thread)?.checkout_id))
            .await
    }

    /// The thread's queue (D15): what the person sent during the open turn that the agent has not
    /// read yet, in the order it will be read.
    pub async fn queue(&self, thread: ThreadId) -> Result<Vec<QueuedMessage>, RuntimeError> {
        self.inner.db.run(move |db| db.queue(thread)).await
    }

    /// Reads the transcript and queue at the same point in time.
    pub async fn transcript_with_queue(
        &self,
        thread: ThreadId,
    ) -> Result<(Transcript, Vec<QueuedMessage>), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.load_transcript_with_queue(thread))
            .await
    }

    /// Em qual ambiente cada tool call da thread rodou, pelo `tool_use_id` (R15): o nome do
    /// ambiente, sem o `@`, ou `localmachine` numa tool local. Uma chamada com um `environment`
    /// fora do turno, que não rodou, e as chamadas de antes do registro ficam de fora.
    pub async fn tool_environments(
        &self,
        thread: ThreadId,
    ) -> Result<std::collections::BTreeMap<String, String>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.tool_environments(thread))
            .await
    }

    /// Apaga a thread com tudo o que é dela, e as filhas dela do mesmo jeito (H11): o transcript
    /// no banco, o JSONL do `transcript_path` e a pasta dos arquivos da thread, com os textos de
    /// hook acima do limite e as imagens dos servidores MCP (I20, I33 e I53 do grill do M4b). Uma
    /// thread com um turno aberto, ou com uma filha com turno aberto, é recusada, e nada é
    /// apagado. A sessão dos hooks da thread acaba sem o `SessionEnd`, e um arquivo que não sai
    /// fica no disco, com um aviso no log.
    ///
    /// Uma thread com checkout isolado leva a cópia junto; com trabalho não mesclado, ela é
    /// recusada com [`RuntimeError::UnmergedWork`], como em [`Runtime::delete_thread_with`] sem
    /// `discard`.
    pub async fn delete_thread(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.delete_thread_with(thread, false).await
    }

    /// A remoção da thread e das filhas, sem a cópia isolada.
    pub(crate) async fn delete_thread_alone(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        let deleted = self
            .inner
            .db
            .run(move |db| db.delete_thread(thread))
            .await?;
        self.inner.sessions.forget(&deleted);
        self.inner.transcripts.forget(&deleted).await;
        for thread in deleted {
            let transcript = self.inner.instance.transcript(thread);
            removed(&transcript, fs::remove_file(&transcript));
            let files = self.inner.instance.thread_files(thread);
            removed(&files, fs::remove_dir_all(&files));
            self.inner
                .events
                .send(crate::InstanceEvent::ThreadDeleted { thread });
        }
        Ok(())
    }
}

/// Avisa no log o arquivo ou a pasta da thread apagada que não saiu; o que já não existia não é
/// um problema.
fn removed(path: &Path, result: io::Result<()>) {
    if let Err(error) = result
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, path = %path.display(), "a deleted thread left a file behind");
    }
}
