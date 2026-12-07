//! As threads que já existem: o workspace de um diretório sem criar outro, a última thread do
//! checkout, a lista do workspace, o transcript e a remoção da thread.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use trama_core::{
    Checkout, MergeIndicator, QueuedMessage, Thread, ThreadId, ThreadMetadata, ThreadStatus,
    Timestamp, TurnId, Workspace, WorkspaceId,
};
use trama_db::{
    Db, DbError, ImportOutcome, ImportedThread, Opened, ThreadState, Transcript,
    WorkspaceAvailability,
};

use crate::instance_events::InstanceEvent;
use crate::runtime::Inner;
use crate::{Runtime, RuntimeError};

/// Uma thread da lista e o status dela.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadSummary {
    pub thread: Thread,
    /// O status derivado do último turno.
    pub status: ThreadStatus,
    /// The parent of a subagent thread or fork.
    pub parent: Option<ThreadId>,
    /// What the open turn waits for, if it waits (L18).
    pub waiting_on: Option<WaitingOn>,
    /// Whether a turn ended after the person last opened the thread (Thread não lida), or the
    /// person marked it as unread since.
    pub unread: bool,
    /// Whether the person pinned the thread (#143).
    pub pinned: bool,
    /// Whether the person bookmarked the thread to find it later (#143).
    pub bookmarked: bool,
    /// How the last merge of the thread's checkout ended, until the person clears it.
    pub merge: Option<MergeIndicator>,
    /// The place of the thread in the order the person dragged in the sidebar (#144), the
    /// smallest first; `None` until it is dragged.
    pub manual_position: Option<i64>,
    /// The place of the thread in Pinned, which has its own manual order.
    pub pinned_position: Option<i64>,
    /// When the last turn that ended came back (#144, "Last Response").
    pub last_response_at: Option<Timestamp>,
    /// What kind of child thread it is, or `None` for a top-level thread (#144, L53).
    pub child_kind: Option<trama_db::ChildKind>,
    /// How far the thread's turns went, which the row of a subagent shows (#169).
    pub progress: Progress,
}

pub use trama_db::Progress;

/// What an open turn waits for before it goes on (L18).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum WaitingOn {
    /// A request of the turn waits for the person to answer it (Aguardando a pessoa). Only the
    /// requests this runtime keeps open count.
    Person,
    /// The provider's usage limit, which resets at `resume_at`: the turn resumes alone then
    /// (Retomada automática).
    UsageLimit { resume_at: Timestamp },
}

impl ThreadSummary {
    fn new(thread: Thread, parent: Option<ThreadId>, state: ThreadState, waits: bool) -> Self {
        let waiting_on = if waits {
            Some(WaitingOn::Person)
        } else {
            state
                .resume_at
                .map(|resume_at| WaitingOn::UsageLimit { resume_at })
        };
        Self {
            status: state.status,
            parent,
            waiting_on,
            unread: state.unread,
            pinned: state.marks.pinned,
            bookmarked: state.marks.bookmarked,
            merge: state.marks.merge,
            manual_position: state.marks.manual_position,
            pinned_position: state.marks.pinned_position,
            last_response_at: state.last_response_at,
            child_kind: state.child_kind,
            progress: state.progress,
            thread,
        }
    }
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

/// The visible threads of the instance in sidebar order (#155): the projects with theirs, and the
/// threads without a project apart.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct InstanceThreads {
    /// The workspaces, the one opened most recently first.
    pub projects: Vec<WorkspaceThreads>,
    /// The threads without a project, the newest first, each child below its parent.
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
    inner: &Inner,
    db: &Db,
    thread: Thread,
    parents: &HashMap<ThreadId, ThreadId>,
) -> Result<ThreadSummary, DbError> {
    let state = db.thread_state(thread.id)?;
    let parent = parents.get(&thread.id).copied();
    let waits = inner.requests.waits(thread.id);
    Ok(ThreadSummary::new(thread, parent, state, waits))
}

/// A árvore a partir de `thread`, com as filhas na ordem das ligações.
fn tree(
    inner: &Inner,
    db: &Db,
    thread: ThreadId,
    parents: &HashMap<ThreadId, ThreadId>,
    order: &[ThreadId],
) -> Result<ThreadTree, DbError> {
    let children = order
        .iter()
        .filter(|child| parents.get(child) == Some(&thread))
        .map(|child| tree(inner, db, *child, parents, order))
        .collect::<Result<_, _>>()?;
    Ok(ThreadTree {
        summary: summary(inner, db, db.thread(thread)?, parents)?,
        children,
    })
}

impl Runtime {
    /// Lists the workspaces and their visible threads from one database snapshot. Workspaces
    /// and top-level threads appear newest first, with children oldest first below each parent.
    /// The threads without a project are left out; [`Runtime::instance_threads`] has them.
    pub async fn workspace_threads(&self) -> Result<Vec<WorkspaceThreads>, RuntimeError> {
        Ok(self.instance_threads().await?.projects)
    }

    /// Lists the workspaces and their visible threads, and the visible threads without a project,
    /// from one database snapshot, in the order of [`Runtime::workspace_threads`].
    pub async fn instance_threads(&self) -> Result<InstanceThreads, RuntimeError> {
        let listed = self.inner.db.run(|db| db.instance_threads()).await?;
        Ok(self.by_project(listed))
    }

    /// Lists the visible and archived threads, respectively, from one database snapshot.
    pub async fn instance_threads_with_archive(
        &self,
    ) -> Result<(InstanceThreads, InstanceThreads), RuntimeError> {
        let (workspaces, visible, archived) = self
            .inner
            .db
            .run(|db| db.instance_threads_with_archive())
            .await?;
        Ok((
            self.by_project((workspaces.clone(), visible)),
            self.by_project((workspaces, archived)),
        ))
    }

    /// Saves a sidebar drag and notifies readers once, unless an endpoint no longer exists.
    pub async fn set_thread_order(
        &self,
        moved: [ThreadId; 2],
        threads: Vec<ThreadId>,
        pinned: Vec<ThreadId>,
    ) -> Result<Option<trama_db::ThreadOrder>, RuntimeError> {
        if threads.is_empty() && pinned.is_empty() {
            return Ok(None);
        }
        let saved = self
            .inner
            .db
            .run(move |db| db.set_thread_order(moved, &threads, &pinned))
            .await?;
        if saved.is_some() {
            self.inner.events.send(InstanceEvent::ThreadOrderChanged);
        }
        Ok(saved)
    }

    fn by_project(
        &self,
        (workspaces, threads): (Vec<Workspace>, Vec<trama_db::ListedThread>),
    ) -> InstanceThreads {
        let waiting = self.inner.requests.waiting_threads();
        let mut by_workspace: HashMap<WorkspaceId, Vec<ThreadSummary>> = HashMap::new();
        let mut without_project = Vec::new();
        for listed in threads {
            let waits = waiting.contains(&listed.thread.id);
            let place = if listed.without_project {
                &mut without_project
            } else {
                by_workspace.entry(listed.thread.workspace_id).or_default()
            };
            place.push(ThreadSummary::new(
                listed.thread,
                listed.parent,
                listed.state,
                waits,
            ));
        }
        let projects = workspaces
            .into_iter()
            .map(|workspace| {
                let threads = sidebar_order(by_workspace.remove(&workspace.id).unwrap_or_default());
                WorkspaceThreads { workspace, threads }
            })
            .collect();
        InstanceThreads {
            projects,
            threads: sidebar_order(without_project),
        }
    }

    /// Creates a thread without a project (#155, L42), with no title and no turn yet: it works in
    /// a folder of its own inside the instance, `threads/<thread>`, with no git, and takes prompts
    /// as any thread.
    pub async fn create_thread_without_project(&self) -> Result<Thread, RuntimeError> {
        let managed = self.inner.instance.threads();
        let inner = self.inner.clone();
        self.inner
            .db
            .run(move |db| {
                let automatic = crate::compaction::automatic_default(&inner, None);
                let thread = db.create_thread_without_project_with_default(&managed, automatic)?;
                inner.events.send(InstanceEvent::ThreadCreated {
                    thread: thread.id,
                    workspace: thread.workspace_id,
                });
                Ok(thread)
            })
            .await
    }

    /// Creates an empty thread in the project (#156, "New Thread in"), with no title and no turn,
    /// in the project's checkout at the root, or its oldest one when none sits there. It makes no
    /// copy and no branch: its isolated checkout, if `workspace.new_thread_checkout` asks for one,
    /// is born with its first turn, as a new thread's.
    pub async fn create_thread(&self, workspace: WorkspaceId) -> Result<Thread, RuntimeError> {
        let inner = self.inner.clone();
        self.inner
            .db
            .run(move |db| {
                let root = db.workspace_root(workspace)?;
                let automatic = crate::compaction::automatic_default(&inner, root.as_deref());
                let thread = db.create_project_thread(workspace, automatic)?;
                inner.events.send(InstanceEvent::ThreadCreated {
                    thread: thread.id,
                    workspace: thread.workspace_id,
                });
                Ok(thread)
            })
            .await
    }

    /// The project the thread belongs to, or none for a thread without a project.
    pub async fn thread_project(
        &self,
        thread: ThreadId,
    ) -> Result<Option<Workspace>, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let workspace = db.thread(thread)?.workspace_id;
                if db.is_without_project(workspace)? {
                    return Ok(None);
                }
                db.workspace(workspace).map(Some)
            })
            .await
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
        let listed = self
            .inner
            .db
            .run(move |db| db.workspace_thread_list(workspace))
            .await?;
        let waiting = self.inner.requests.waiting_threads();
        Ok(sidebar_order(
            listed
                .into_iter()
                .map(|listed| {
                    let waits = waiting.contains(&listed.thread.id);
                    ThreadSummary::new(listed.thread, listed.parent, listed.state, waits)
                })
                .collect(),
        ))
    }

    /// A árvore de threads mãe e filhas em que a thread está (H11), a partir da thread que não é
    /// filha de nenhuma.
    pub async fn thread_tree(&self, thread: ThreadId) -> Result<ThreadTree, RuntimeError> {
        let inner = std::sync::Arc::clone(&self.inner);
        self.inner
            .db
            .run(move |db| {
                let workspace = db.thread(thread)?.workspace_id;
                let links = db.workspace_thread_links(workspace)?;
                let order: Vec<ThreadId> = links.iter().map(|&(child, _)| child).collect();
                let parents: HashMap<_, _> = links.into_iter().collect();
                let mut root = thread;
                while let Some(parent) = parents.get(&root) {
                    root = *parent;
                }
                tree(&inner, db, root, &parents, &order)
            })
            .await
    }

    /// Records that the person opened the thread now (Thread não lida): the turns that ended so
    /// far are seen, until another ends. Every reader of the instance hears it.
    pub async fn mark_thread_opened(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.mark_thread_opened(thread))
            .await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadOpened { thread });
        Ok(())
    }

    /// Records only the finished turns included in the opened transcript, even if another turn
    /// finishes before the write runs.
    pub async fn mark_thread_seen(
        &self,
        thread: ThreadId,
        seen: Option<TurnId>,
    ) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.mark_thread_seen(thread, seen))
            .await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadOpened { thread });
        Ok(())
    }

    /// Acknowledges an update to the open transcript while preserving an explicit unread mark.
    pub async fn mark_thread_view_updated(
        &self,
        thread: ThreadId,
        seen: Option<TurnId>,
    ) -> Result<(), RuntimeError> {
        self.inner
            .db
            .run(move |db| db.mark_thread_view_updated(thread, seen))
            .await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadOpened { thread });
        Ok(())
    }

    /// Pins the thread, or unpins it (#143). Every reader of the instance hears it.
    pub async fn set_thread_pinned(
        &self,
        thread: ThreadId,
        pinned: bool,
    ) -> Result<(), RuntimeError> {
        self.changed(thread, move |db| db.set_thread_pinned(thread, pinned))
            .await
    }

    /// Bookmarks the thread to find it later, or removes the bookmark (#143).
    pub async fn set_thread_bookmarked(
        &self,
        thread: ThreadId,
        bookmarked: bool,
    ) -> Result<(), RuntimeError> {
        self.changed(thread, move |db| {
            db.set_thread_bookmarked(thread, bookmarked)
        })
        .await
    }

    /// Marks the thread as unread (Thread não lida), until the person opens it again (#143).
    pub async fn mark_thread_unread(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.changed(thread, move |db| db.mark_thread_unread(thread))
            .await
    }

    /// Marks every thread as unread in one write ("Mark All as Unread" of a project, #160);
    /// every reader of the instance hears each thread. A thread that does not exist refuses the
    /// whole list.
    pub async fn mark_threads_unread(&self, threads: Vec<ThreadId>) -> Result<(), RuntimeError> {
        self.change_thread_marks(threads, Db::mark_threads_unread)
            .await
    }

    /// Pins or unpins every thread in one write ("Unpin All" of Pinned, #160), with the refusal
    /// of [`Runtime::mark_threads_unread`].
    pub async fn set_threads_pinned(
        &self,
        threads: Vec<ThreadId>,
        pinned: bool,
    ) -> Result<(), RuntimeError> {
        self.change_thread_marks(threads, move |db, threads| {
            db.set_threads_pinned(threads, pinned)
        })
        .await
    }

    async fn change_thread_marks(
        &self,
        threads: Vec<ThreadId>,
        change: impl FnOnce(&mut Db, &[ThreadId]) -> Result<(), DbError> + Send + 'static,
    ) -> Result<(), RuntimeError> {
        let events = self.inner.events.clone();
        self.inner
            .db
            .run(move |db| {
                change(db, &threads)?;
                // A committed batch must notify readers even if the caller has stopped waiting.
                let mut seen = HashSet::new();
                for thread in threads.into_iter().filter(|thread| seen.insert(*thread)) {
                    events.send(InstanceEvent::ThreadChanged { thread });
                }
                Ok(())
            })
            .await
    }

    /// Clears the indicator of the thread's last merge ("Clear Merge Indicators", #143).
    pub async fn clear_merge_indicators(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.changed(thread, move |db| db.set_merge_indicator(thread, None))
            .await
    }

    /// Renames the thread (#143). A title with only spaces leaves the thread without one, as
    /// "Untitled Thread".
    pub async fn rename_thread(&self, thread: ThreadId, title: String) -> Result<(), RuntimeError> {
        self.inner
            .db
            .write(thread, move |db, version| {
                db.rename_thread_manually(thread, &title, version)
            })
            .await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadChanged { thread });
        Ok(())
    }

    /// Runs the change of the thread in the database and tells every reader of the instance.
    async fn changed(
        &self,
        thread: ThreadId,
        change: impl FnOnce(&mut Db) -> Result<(), DbError> + Send + 'static,
    ) -> Result<(), RuntimeError> {
        self.inner.db.run(change).await?;
        self.inner
            .events
            .send(InstanceEvent::ThreadChanged { thread });
        Ok(())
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

    /// Grava uma thread que veio de outro app (#192): nova, ou, se ela já foi importada, só com
    /// os segmentos que ainda não tinha.
    pub async fn import_thread(
        &self,
        thread: ImportedThread,
    ) -> Result<ImportOutcome, RuntimeError> {
        let (outcome, ()) = self
            .store_import(move |db| Ok((db.import_thread(&thread)?, ())))
            .await?;
        Ok(outcome)
    }

    pub(crate) async fn store_import<T: Send + 'static>(
        &self,
        write: impl FnOnce(&mut trama_db::Db) -> Result<(ImportOutcome, T), trama_db::DbError>
        + Send
        + 'static,
    ) -> Result<(ImportOutcome, T), RuntimeError> {
        let (outcome, workspace, details) = self
            .inner
            .db
            .run(move |db| {
                let (outcome, details) = write(db)?;
                let workspace = db.thread(outcome.thread())?.workspace_id;
                Ok((outcome, workspace, details))
            })
            .await?;
        match outcome {
            ImportOutcome::Created(imported) => {
                self.inner.events.send(InstanceEvent::ThreadCreated {
                    thread: imported.thread,
                    workspace,
                });
                self.inner.events.send(InstanceEvent::TagsChanged);
            }
            ImportOutcome::Updated(imported) => {
                self.inner.events.send(InstanceEvent::ThreadChanged {
                    thread: imported.thread,
                });
            }
            ImportOutcome::Unchanged(_) => {}
        }
        Ok((outcome, details))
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

    /// The workspace root used to coordinate edits across the thread's checkouts.
    pub async fn thread_workspace_root(
        &self,
        thread: ThreadId,
    ) -> Result<Option<PathBuf>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.workspace_root(db.thread(thread)?.workspace_id))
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
    /// A thread without a project takes its folder, `threads/<thread>`, and the hidden workspace
    /// behind it along (L45).
    ///
    /// Uma thread com checkout isolado leva a cópia junto; com trabalho não mesclado, ela é
    /// recusada com [`RuntimeError::UnmergedWork`], como em [`Runtime::delete_thread_with`] sem
    /// `discard`.
    pub async fn delete_thread(&self, thread: ThreadId) -> Result<(), RuntimeError> {
        self.delete_thread_with(thread, false).await
    }

    /// Releases the runtime state and files of a family already deleted from the database.
    pub(crate) async fn forget_deleted_threads(&self, deleted: Vec<ThreadId>) {
        self.inner.sessions.forget(&deleted);
        for &thread in &deleted {
            self.inner.terminals.stop_agent_commands(Some(thread)).await;
            self.inner.terminals.forget_thread(thread);
        }
        self.inner.transcripts.forget(&deleted).await;
        for thread in deleted {
            let transcript = self.inner.instance.transcript(thread);
            removed(&transcript, fs::remove_file(&transcript));
            let files = self.inner.instance.thread_files(thread);
            removed(&files, fs::remove_dir_all(&files));
            // A thread without a project takes its folder along (L45); the others have none.
            let folder = self.inner.instance.threads().join(thread.to_string());
            removed(&folder, fs::remove_dir_all(&folder));
            self.inner
                .events
                .send(crate::InstanceEvent::ThreadDeleted { thread });
        }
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
