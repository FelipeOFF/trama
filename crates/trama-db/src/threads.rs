//! Threads de um workspace.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    CheckoutId, MutationVersion, Thread, ThreadId, ThreadStatus, TimelineId, Timestamp, TurnId,
    Workspace, WorkspaceId,
};

use crate::batch;
use crate::isolation::{
    FamilyIsolations, discard_family_checkouts, family_isolations_in, timeline_heads_in,
};
use crate::stored::{non_negative, saturated};
use crate::turns::{RawTurn, TURN_COLUMNS, read_turn};
use crate::{Db, DbError};

const THREAD_COLUMNS: &str = "id, workspace_id, checkout_id, title, archived, mutation_version, \
                              created_at, updated_at, last_prompted_at";

/// What the sidebar shows of a thread besides its fields: the status, the usage limit its open
/// turn waits for and whether the person has not seen its last ended turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct ThreadState {
    pub status: ThreadStatus,
    /// When the usage limit the open turn waits for resets (H07), if it waits.
    pub resume_at: Option<Timestamp>,
    /// Whether a turn ended after the person last opened the thread (Thread não lida), or the
    /// person marked it as unread since.
    pub unread: bool,
    /// What the person keeps on the thread from its menu: pin, bookmark and the merge indicator.
    pub marks: crate::thread_marks::Marks,
    /// When the last turn the agent answered ended, if one did (#144, "Last Response", L50).
    pub last_response_at: Option<Timestamp>,
    /// What kind of child thread it is, or `None` for a top-level thread (#144, L53).
    pub child_kind: Option<crate::ChildKind>,
    /// How far the thread's turns went, which the row of a subagent shows (#169).
    pub progress: Progress,
}

/// How far the turns of a thread went (#169).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Progress {
    /// No turn yet, as a subagent that has not started working, or a native subagent whose turn
    /// waits for a slot of the limits (L104), for its first task or any later one.
    Queued,
    /// The last turn was cancelled, as a subagent stopped before it returned.
    Stopped,
    /// It has turns, and the last was not cancelled.
    #[default]
    Started,
}

impl Progress {
    /// The progress of a thread whose last turn is `last`, and that waits in the queue of the
    /// native subagents if `queued`.
    const fn of(last: &LastTurn, queued: bool) -> Self {
        if queued || !last.started {
            Self::Queued
        } else if last.stopped {
            Self::Stopped
        } else {
            Self::Started
        }
    }
}

/// A visible thread of the instance, with its parent and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ListedThread {
    pub thread: Thread,
    pub parent: Option<ThreadId>,
    pub state: ThreadState,
    /// Whether the thread has no project (#155): it shows under "Threads", apart from them.
    pub without_project: bool,
}

/// Whether the thread `{thread}` has a turn that ended after the last one the person saw, or the
/// person marked it as unread after opening it.
const UNREAD: &str = "(EXISTS (SELECT 1 FROM turns
     WHERE turns.thread_id = {thread} AND turns.finished_at IS NOT NULL
       AND turns.turn_index > coalesce(
           (SELECT seen_turn FROM thread_reads WHERE thread_reads.thread_id = {thread}), -1))
     OR coalesce(
           (SELECT marked_unread FROM thread_reads WHERE thread_reads.thread_id = {thread}), 0)
        = 1)";

/// When the last turn of the thread `{thread}` that contains an agent reply ended (L50).
const LAST_RESPONSE: &str = "(SELECT max(finished_at) FROM turns
    WHERE turns.thread_id = {thread} AND finished_at IS NOT NULL
      AND EXISTS (SELECT 1 FROM messages
           WHERE messages.turn_id = turns.id AND messages.role = 'assistant'))";

/// What the sidebar reads of the thread's last turn: the status it gives the thread, the usage
/// limit it waits for, whether there is one and whether it was cancelled.
pub struct LastTurn {
    pub status: ThreadStatus,
    resume_at: Option<Timestamp>,
    pub started: bool,
    pub stopped: bool,
}

impl LastTurn {
    /// The state of the thread whose last turn is `turn`, or of one with no turn yet.
    pub fn of(turn: Option<&RawTurn>) -> Result<Self, DbError> {
        let Some(turn) = turn else {
            return Ok(Self {
                status: ThreadStatus::Idle,
                resume_at: None,
                started: false,
                stopped: false,
            });
        };
        let (status, resume_at) = turn.thread_status()?.1;
        Ok(Self {
            status,
            resume_at,
            started: true,
            stopped: turn.cancelled(),
        })
    }
}
type InstanceThreadLists = (Vec<Workspace>, Vec<ListedThread>, Vec<ListedThread>);

enum ReadThrough {
    Latest,
    Snapshot { seen: Option<TurnId>, opening: bool },
}

fn latest_statuses(
    tx: &Transaction<'_>,
    archived: bool,
    workspace: Option<WorkspaceId>,
) -> Result<HashMap<ThreadId, LastTurn>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {TURN_COLUMNS} FROM turns WHERE id IN (
            SELECT (SELECT id FROM turns WHERE thread_id = threads.id
                    ORDER BY turn_index DESC LIMIT 1)
            FROM threads WHERE archived = ?1 AND (?2 IS NULL OR workspace_id = ?2)
         )"
    ))?;
    let rows = statement.query_map(
        params![archived, workspace.as_ref().map(WorkspaceId::as_bytes)],
        read_turn,
    )?;
    rows.map(|row| {
        let row = row?;
        Ok((row.thread()?, LastTurn::of(Some(&row))?))
    })
    .collect()
}

/// The threads of the instance that are archived, or else the visible ones, newest first.
fn listed_threads(
    tx: &Transaction<'_>,
    archived: bool,
    workspace: Option<WorkspaceId>,
) -> Result<Vec<ListedThread>, DbError> {
    let mut statuses = latest_statuses(tx, archived, workspace)?;
    let queued = crate::subagent_queue::queued_threads(tx)?;
    let unread = UNREAD.replace("{thread}", "threads.id");
    let last_response = LAST_RESPONSE.replace("{thread}", "threads.id");
    let marks = crate::thread_marks::MARKS.replace("{thread}", "threads.id");
    let child_kind = crate::fork::CHILD_KIND.replace("{thread}", "threads.id");
    let without_project =
        crate::no_project::WITHOUT_PROJECT.replace("{workspace}", "threads.workspace_id");
    let mut statement = tx.prepare(&format!(
        "SELECT {THREAD_COLUMNS},
                coalesce(
                    (SELECT parent_thread_id FROM thread_children WHERE thread_id = threads.id),
                    (SELECT parent_thread_id FROM thread_forks WHERE thread_id = threads.id)),
                {unread}, {without_project}, {last_response}, {child_kind}, {marks}
         FROM threads WHERE archived = ?1 AND (?2 IS NULL OR workspace_id = ?2)
           AND NOT EXISTS (SELECT 1 FROM thread_forks WHERE thread_id = threads.id AND pending)
         ORDER BY created_at DESC, id DESC"
    ))?;
    let rows = statement.query_map(
        params![archived, workspace.as_ref().map(WorkspaceId::as_bytes)],
        |row| {
            Ok((
                read_thread(row)?,
                row.get::<_, Option<Vec<u8>>>(9)?,
                row.get::<_, bool>(10)?,
                row.get::<_, bool>(11)?,
                row.get::<_, Option<i64>>(12)?,
                row.get::<_, Option<String>>(13)?,
                crate::thread_marks::Marks::read(row, 14)?,
            ))
        },
    )?;
    rows.map(|row| {
        let (raw, parent, unread, without_project, last_response, child_kind, marks) = row?;
        let thread = raw.into_thread()?;
        let last = match statuses.remove(&thread.id) {
            Some(last) => last,
            None => LastTurn::of(None)?,
        };
        let parent = parent.as_deref().map(ThreadId::from_bytes).transpose()?;
        let waiting = queued.contains(&thread.id);
        Ok(ListedThread {
            thread,
            parent,
            state: ThreadState {
                status: last.status,
                resume_at: last.resume_at,
                unread,
                marks,
                last_response_at: last_response.map(Timestamp::from_millis),
                child_kind: child_kind
                    .as_deref()
                    .map(crate::ChildKind::parse)
                    .transpose()?,
                progress: Progress::of(&last, waiting),
            },
            without_project,
        })
    })
    .collect()
}

struct RawThread {
    id: Vec<u8>,
    workspace_id: Vec<u8>,
    checkout_id: Vec<u8>,
    title: Option<String>,
    archived: bool,
    mutation_version: i64,
    created_at: i64,
    updated_at: i64,
    last_prompted_at: Option<i64>,
}

impl RawThread {
    fn into_thread(self) -> Result<Thread, DbError> {
        Ok(Thread {
            id: ThreadId::from_bytes(&self.id)?,
            workspace_id: WorkspaceId::from_bytes(&self.workspace_id)?,
            checkout_id: CheckoutId::from_bytes(&self.checkout_id)?,
            title: self.title,
            archived: self.archived,
            mutation_version: MutationVersion::new(non_negative(
                "threads.mutation_version",
                self.mutation_version,
            )?),
            created_at: Timestamp::from_millis(self.created_at),
            updated_at: Timestamp::from_millis(self.updated_at),
            last_prompted_at: self.last_prompted_at.map(Timestamp::from_millis),
        })
    }
}

fn read_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawThread> {
    Ok(RawThread {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        checkout_id: row.get(2)?,
        title: row.get(3)?,
        archived: row.get(4)?,
        mutation_version: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        last_prompted_at: row.get(8)?,
    })
}

pub fn clean_title(title: Option<&str>) -> Option<String> {
    title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
}

pub fn insert_thread(
    tx: &Transaction<'_>,
    id: ThreadId,
    checkout: CheckoutId,
    primary: Option<CheckoutId>,
    title: Option<&str>,
    now: Timestamp,
    automatic: Option<bool>,
) -> Result<Thread, DbError> {
    let changed = tx.execute(
        "INSERT INTO threads (id, workspace_id, checkout_id, title, archived,
         mutation_version, created_at, updated_at, primary_checkout_id)
         SELECT ?1, workspace_id, id, ?3, 0, 0, ?4, ?4, ?5 FROM checkouts WHERE id = ?2",
        params![
            id.as_bytes(),
            checkout.as_bytes(),
            clean_title(title),
            now.as_millis(),
            primary.as_ref().map(CheckoutId::as_bytes),
        ],
    )?;
    if changed == 0 {
        return Err(DbError::NotFound {
            entity: "checkout",
            id: checkout.to_string(),
        });
    }
    crate::compaction_modes::store_automatic_default(tx, id, automatic)?;
    load_thread(tx, id)
}

pub fn load_thread(conn: &rusqlite::Connection, id: ThreadId) -> Result<Thread, DbError> {
    conn.query_row(
        &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1"),
        [id.as_bytes()],
        read_thread,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "thread",
        id: id.to_string(),
    })?
    .into_thread()
}

/// Sobe a `mutation_version` da thread se ela ainda for a que a escrita declarou.
///
/// O `UPDATE … WHERE mutation_version = ?` decide e grava no mesmo statement, dentro da
/// transação `BEGIN IMMEDIATE` da mutação. Sem linha alterada, a escrita é recusada com
/// [`DbError::Conflict`] e a transação inteira volta atrás.
pub fn claim_version(
    tx: &Transaction<'_>,
    thread: ThreadId,
    expected: MutationVersion,
    now: Timestamp,
) -> Result<MutationVersion, DbError> {
    let changed = tx.execute(
        "UPDATE threads SET mutation_version = mutation_version + 1, updated_at = ?3
         WHERE id = ?1 AND mutation_version = ?2",
        params![
            thread.as_bytes(),
            saturated(expected.get()),
            now.as_millis()
        ],
    )?;
    if changed == 1 {
        return Ok(expected.next());
    }
    let actual = load_thread(tx, thread)?.mutation_version;
    Err(DbError::Conflict {
        thread: thread.to_string(),
        expected: expected.get(),
        actual: actual.get(),
    })
}

/// O que a thread apagada leva junto, na ordem em que as referências deixam apagar: cada statement
/// recebe a lista das threads apagadas em `{list}`.
const ERASED: [&str; 39] = [
    "DELETE FROM line_authors WHERE thread_id IN ({list})",
    "DELETE FROM thread_land_results WHERE thread_id IN ({list})",
    "DELETE FROM thread_attachments WHERE thread_id IN ({list})",
    "DELETE FROM thread_highlights WHERE thread_id IN ({list})",
    "DELETE FROM inbox_notifications WHERE thread_id IN ({list})",
    "DELETE FROM thread_reads WHERE thread_id IN ({list})",
    "DELETE FROM thread_tags WHERE thread_id IN ({list})",
    "DELETE FROM thread_marks WHERE thread_id IN ({list})",
    "DELETE FROM thread_state_blocks WHERE thread_id IN ({list})",
    "DELETE FROM isolated_checkouts WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_writes WHERE thread_id IN ({list})",
    "DELETE FROM thread_isolations WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_files WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_roots WHERE thread_id IN ({list})",
    "DELETE FROM turn_checkout_threads WHERE thread_id IN ({list})",
    "DELETE FROM turn_environments WHERE thread_id IN ({list})",
    "DELETE FROM tool_environments WHERE thread_id IN ({list})",
    "DELETE FROM skill_hooks_spent WHERE invocation_id IN
     (SELECT id FROM skill_invocations WHERE thread_id IN ({list}))",
    "DELETE FROM skill_invocations WHERE thread_id IN ({list})",
    "DELETE FROM tool_output_pages WHERE thread_id IN ({list})",
    "DELETE FROM tool_outputs WHERE thread_id IN ({list})",
    "DELETE FROM thread_compactions WHERE thread_id IN ({list})",
    "DELETE FROM request_usage WHERE thread_id IN ({list})",
    "DELETE FROM agent_turn_costs WHERE thread_id IN ({list})",
    "DELETE FROM agent_cost_baselines WHERE thread_id IN ({list})",
    "DELETE FROM send_now_requests WHERE turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM queue_successors WHERE ended_turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM queue_successors WHERE next_turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM acp_sessions WHERE thread_id IN ({list})",
    "DELETE FROM messages WHERE thread_id IN ({list})",
    "DELETE FROM queued_messages WHERE thread_id IN ({list})",
    "DELETE FROM thread_metadata WHERE thread_id IN ({list})",
    "DELETE FROM thread_settings WHERE thread_id IN ({list})",
    "DELETE FROM subagent_queue WHERE thread_id IN ({list})",
    "DELETE FROM subagent_queue_parents WHERE parent_thread_id IN ({list})",
    "DELETE FROM thread_children WHERE thread_id IN ({list})",
    "DELETE FROM thread_forks WHERE thread_id IN ({list})",
    "DELETE FROM turns WHERE thread_id IN ({list})",
    "DELETE FROM threads WHERE id IN ({list})",
];

pub const FAMILY_CTE: &str = "WITH RECURSIVE family (id) AS (
             SELECT ?1
             UNION ALL
             SELECT thread_children.thread_id FROM thread_children
             JOIN family ON thread_children.parent_thread_id = family.id
             UNION ALL
             SELECT thread_forks.thread_id FROM thread_forks
             JOIN family ON thread_forks.parent_thread_id = family.id
             WHERE ?2
         )";

/// A thread e as filhas dela, cada uma com as suas (H11), a pedida primeiro. The forks of a
/// thread (#142) count as its children.
pub fn family(tx: &Transaction<'_>, id: ThreadId) -> Result<Vec<ThreadId>, DbError> {
    family_with(tx, id, true)
}

/// The threads that share work with this one. Forks have their own checkout.
pub fn attached_family(tx: &Transaction<'_>, id: ThreadId) -> Result<Vec<ThreadId>, DbError> {
    family_with(tx, id, false)
}

fn family_with(
    tx: &Transaction<'_>,
    id: ThreadId,
    include_forks: bool,
) -> Result<Vec<ThreadId>, DbError> {
    let mut statement = tx.prepare(&format!("{FAMILY_CTE} SELECT id FROM family"))?;
    let rows = statement.query_map(params![id.as_bytes(), include_forks], |row| {
        row.get::<_, Vec<u8>>(0)
    })?;
    rows.map(|row| Ok(ThreadId::from_bytes(&row?)?)).collect()
}

pub fn check_family_idle(tx: &Transaction<'_>, values: &[&dyn ToSql]) -> Result<(), DbError> {
    let running = batch::select(
        tx,
        "SELECT thread_id FROM turns WHERE thread_id IN ({list})
         AND state IN ('pending', 'streaming', 'waiting') LIMIT 1",
        &[],
        values,
        |row| row.get::<_, Vec<u8>>(0),
    )?;
    if let Some(running) = running.first() {
        return Err(DbError::ThreadRunning {
            thread: ThreadId::from_bytes(running)?.to_string(),
        });
    }
    Ok(())
}

impl Db {
    /// Reads the workspaces, visible threads, parents and statuses in one read snapshot.
    pub fn instance_threads(&self) -> Result<(Vec<Workspace>, Vec<ListedThread>), DbError> {
        self.read(|tx| {
            Ok((
                crate::workspaces::list_workspaces(tx)?,
                listed_threads(tx, false, None)?,
            ))
        })
    }

    /// Reads visible and archived threads in the same snapshot. A thread moving between the two
    /// lists must appear exactly once.
    pub fn instance_threads_with_archive(&self) -> Result<InstanceThreadLists, DbError> {
        self.read(|tx| {
            Ok((
                crate::workspaces::list_workspaces(tx)?,
                listed_threads(tx, false, None)?,
                listed_threads(tx, true, None)?,
            ))
        })
    }

    /// The state of the thread: its status, the usage limit its open turn waits for and whether
    /// it is unread.
    pub fn thread_state(&self, thread: ThreadId) -> Result<ThreadState, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let last = tx
                .query_row(
                    &format!(
                        "SELECT {TURN_COLUMNS} FROM turns WHERE thread_id = ?1
                         ORDER BY turn_index DESC LIMIT 1"
                    ),
                    [thread.as_bytes()],
                    read_turn,
                )
                .optional()?;
            let last = LastTurn::of(last.as_ref())?;
            let (unread, last_response, child_kind, marks) = tx.query_row(
                &format!(
                    "SELECT {}, {}, {}, {}",
                    UNREAD.replace("{thread}", "?1"),
                    LAST_RESPONSE.replace("{thread}", "?1"),
                    crate::fork::CHILD_KIND.replace("{thread}", "?1"),
                    crate::thread_marks::MARKS.replace("{thread}", "?1")
                ),
                [thread.as_bytes()],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<String>>(2)?,
                        crate::thread_marks::Marks::read(row, 3)?,
                    ))
                },
            )?;
            Ok(ThreadState {
                status: last.status,
                resume_at: last.resume_at,
                unread,
                marks,
                last_response_at: last_response.map(Timestamp::from_millis),
                child_kind: child_kind
                    .as_deref()
                    .map(crate::ChildKind::parse)
                    .transpose()?,
                progress: Progress::of(
                    &last,
                    crate::subagent_queue::queued_threads(tx)?.contains(&thread),
                ),
            })
        })
    }

    /// Records that the person opened the thread now: the turns that ended so far are seen, and
    /// the thread is no longer unread until another turn ends.
    pub fn mark_thread_opened(&mut self, thread: ThreadId) -> Result<(), DbError> {
        self.record_thread_read(thread, ReadThrough::Latest)
    }

    /// Records the last finished turn in the transcript the person saw, if any.
    pub fn mark_thread_seen(
        &mut self,
        thread: ThreadId,
        seen: Option<TurnId>,
    ) -> Result<(), DbError> {
        self.record_thread_read(
            thread,
            ReadThrough::Snapshot {
                seen,
                opening: true,
            },
        )
    }

    /// Advances the visible transcript without clearing a manual unread mark.
    pub fn mark_thread_view_updated(
        &mut self,
        thread: ThreadId,
        seen: Option<TurnId>,
    ) -> Result<(), DbError> {
        self.record_thread_read(
            thread,
            ReadThrough::Snapshot {
                seen,
                opening: false,
            },
        )
    }

    fn record_thread_read(
        &mut self,
        thread: ThreadId,
        through: ReadThrough,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let (latest, seen, opening) = match through {
                ReadThrough::Latest => (true, None, true),
                ReadThrough::Snapshot { seen, opening } => (false, seen, opening),
            };
            tx.execute(
                "INSERT INTO thread_reads (thread_id, opened_at, seen_turn, marked_unread)
                 VALUES (?1, ?2, CASE WHEN ?3 THEN (
                     SELECT max(turn_index) FROM turns
                     WHERE thread_id = ?1 AND finished_at IS NOT NULL
                 ) ELSE (
                     SELECT turn_index FROM turns
                     WHERE id = ?4 AND thread_id = ?1 AND finished_at IS NOT NULL
                 ) END, 0)
                 ON CONFLICT (thread_id) DO UPDATE
                 SET opened_at = excluded.opened_at,
                     marked_unread = CASE WHEN ?5 THEN 0 ELSE thread_reads.marked_unread END,
                     seen_turn = CASE
                         WHEN excluded.seen_turn > coalesce(thread_reads.seen_turn, -1)
                         THEN excluded.seen_turn ELSE thread_reads.seen_turn END",
                params![
                    thread.as_bytes(),
                    clock.now().as_millis(),
                    latest,
                    seen.as_ref().map(TurnId::as_bytes),
                    opening,
                ],
            )?;
            Ok(())
        })
    }

    /// As threads dadas, pelo id, numa leitura só; um id que não existe fica de fora.
    pub fn threads_by_id(&self, ids: &[ThreadId]) -> Result<HashMap<ThreadId, Thread>, DbError> {
        let bytes: Vec<&[u8; 16]> = ids.iter().map(ThreadId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = bytes.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            batch::select(
                tx,
                &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id IN ({{list}})"),
                &[],
                &values,
                read_thread,
            )?
            .into_iter()
            .map(|raw| {
                let thread = raw.into_thread()?;
                Ok((thread.id, thread))
            })
            .collect()
        })
    }

    /// Cria uma thread no checkout dado, com título opcional.
    ///
    /// A thread pertence ao workspace do checkout. Um título vazio ou só com espaços vira
    /// thread sem título.
    pub fn create_thread(
        &mut self,
        checkout: CheckoutId,
        title: Option<&str>,
    ) -> Result<Thread, DbError> {
        self.create_thread_as(ThreadId::new(), checkout, title)
    }

    /// Como [`Db::create_thread`], com o id dado: quem manda o prompt de uma thread nova conhece o
    /// id dela antes de gravá-la, como os hooks que recebem o prompt com o `session_id`.
    pub fn create_thread_as(
        &mut self,
        id: ThreadId,
        checkout: CheckoutId,
        title: Option<&str>,
    ) -> Result<Thread, DbError> {
        self.create_thread_in(id, checkout, None, title, (None, false))
    }

    /// Como [`Db::create_thread_as`], com o membro principal da thread na raiz de um workspace
    /// virtual (K34), que fica fixo. A thread nasce com a compactação automática `automatic` e,
    /// com `on_default`, no modelo padrão (L189), quando o prompt que a cria não pede modelo.
    pub fn create_thread_in(
        &mut self,
        id: ThreadId,
        checkout: CheckoutId,
        primary: Option<CheckoutId>,
        title: Option<&str>,
        (automatic, on_default): (Option<bool>, bool),
    ) -> Result<Thread, DbError> {
        self.write_new_thread(|tx, clock| {
            let thread = insert_thread(tx, id, checkout, primary, title, clock.now(), automatic)?;
            if on_default {
                crate::model_defaults::follow_default(tx, id)?;
            }
            Ok((thread, Some(id)))
        })
    }

    /// Uma thread pelo id.
    pub fn thread(&self, id: ThreadId) -> Result<Thread, DbError> {
        let thread = load_thread(&self.conn, id)?;
        if thread.archived {
            crate::fork::check_published(&self.conn, id)?;
        }
        Ok(thread)
    }

    /// As threads de um workspace, da mais recente para a mais antiga.
    ///
    /// A lista padrão deixa as arquivadas de fora; `include_archived` as traz junto.
    pub fn list_threads(
        &self,
        workspace: WorkspaceId,
        include_archived: bool,
    ) -> Result<Vec<Thread>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {THREAD_COLUMNS} FROM threads
             WHERE workspace_id = ?1 AND (?2 OR archived = 0)
             AND NOT EXISTS (SELECT 1 FROM thread_forks WHERE thread_id = threads.id AND pending)
             ORDER BY created_at DESC, id DESC"
        ))?;
        let rows =
            statement.query_map(params![workspace.as_bytes(), include_archived], read_thread)?;
        rows.map(|row| row?.into_thread()).collect()
    }

    /// Lists the workspace's unarchived threads with status and parent in one snapshot.
    pub fn workspace_thread_list(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<ListedThread>, DbError> {
        self.read(|tx| listed_threads(tx, false, Some(workspace)))
    }

    /// Links of a workspace's threads, including forks. A no-project fork has its own workspace.
    pub fn workspace_thread_links(
        &self,
        workspace: WorkspaceId,
    ) -> Result<Vec<(ThreadId, ThreadId)>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT links.thread_id, links.parent_thread_id FROM (
                     SELECT thread_id, parent_thread_id FROM thread_children
                     UNION ALL
                     SELECT thread_id, parent_thread_id FROM thread_forks WHERE NOT pending
                 ) AS links JOIN threads ON threads.id = links.thread_id
                 WHERE workspace_id = ?1 OR workspace_id IN (
                    SELECT workspace_id FROM no_project_workspaces WHERE EXISTS (
                        SELECT 1 FROM no_project_workspaces WHERE workspace_id = ?1
                    )
                 ) ORDER BY threads.created_at, threads.id",
            )?;
            let rows = statement.query_map([workspace.as_bytes()], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            rows.map(|row| {
                let (child, parent) = row?;
                Ok((
                    ThreadId::from_bytes(&child)?,
                    ThreadId::from_bytes(&parent)?,
                ))
            })
            .collect()
        })
    }

    /// Troca o título da thread; `None` ou texto vazio tira o título.
    pub fn rename_thread(
        &mut self,
        id: ThreadId,
        title: Option<&str>,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.save_title(id, title, expected, false)
    }

    /// Saves a manual title and invalidates generation requests started before it.
    pub fn rename_thread_manually(
        &mut self,
        id: ThreadId,
        title: &str,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.save_title(id, Some(title), expected, true)
    }

    fn save_title(
        &mut self,
        id: ThreadId,
        title: Option<&str>,
        expected: MutationVersion,
        manual: bool,
    ) -> Result<Thread, DbError> {
        let title = clean_title(title);
        self.write(|tx, clock| {
            claim_version(tx, id, expected, clock.now())?;
            tx.execute(
                "UPDATE threads SET title = ?2 WHERE id = ?1",
                params![id.as_bytes(), title],
            )?;
            if manual {
                tx.execute(
                    "UPDATE thread_metadata SET title_invalidated_through = requested
                     WHERE thread_id = ?1",
                    [id.as_bytes()],
                )?;
            }
            load_thread(tx, id)
        })
    }

    /// Arquiva ou desarquiva a thread.
    pub fn set_archived(
        &mut self,
        id: ThreadId,
        archived: bool,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.write(|tx, clock| {
            crate::fork::check_published(tx, id)?;
            claim_version(tx, id, expected, clock.now())?;
            tx.execute(
                "UPDATE threads SET archived = ?2 WHERE id = ?1",
                params![id.as_bytes(), archived],
            )?;
            load_thread(tx, id)
        })
    }

    /// Apaga a thread e as filhas dela (H11) com tudo o que é delas: os turnos, as mensagens, a
    /// fila, os marcadores de compactação, as saídas guardadas, as skills invocadas, a sessão do
    /// agente, o resumo, os ambientes dos turnos e das tool calls e os registros de uso por
    /// request; a tabela diária fica. Uma thread com turno aberto, ou com uma filha com turno
    /// aberto, é recusada com [`DbError::ThreadRunning`], e nada é apagado. Devolve as threads
    /// apagadas, a pedida primeiro.
    pub fn delete_thread(&mut self, id: ThreadId) -> Result<Vec<ThreadId>, DbError> {
        self.write(|tx, _| {
            load_thread(tx, id)?;
            let threads = family(tx, id)?;
            delete_family_in(tx, threads, None)
        })
    }

    /// Removes the inspected family and its mounts in one write. Returns no deletion if a
    /// timeline changed since it was inspected.
    pub fn delete_checked_family(
        &mut self,
        id: ThreadId,
        checked: &FamilyIsolations,
        heads: Option<&HashMap<TimelineId, Vec<u8>>>,
    ) -> Result<Option<Vec<ThreadId>>, DbError> {
        self.write(|tx, _| {
            let current = family_isolations_in(tx, id)?;
            if checked != &current {
                return Err(DbError::ThreadFamilyChanged {
                    thread: id.to_string(),
                });
            }
            if let Some(heads) = heads {
                let timelines: Vec<_> = heads.keys().copied().collect();
                if &timeline_heads_in(tx, &timelines)? != heads {
                    return Ok(None);
                }
            }
            delete_family_in(tx, current.threads, Some(checked)).map(Some)
        })
    }
}

fn delete_family_in(
    tx: &Transaction<'_>,
    threads: Vec<ThreadId>,
    checked: Option<&FamilyIsolations>,
) -> Result<Vec<ThreadId>, DbError> {
    let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    check_family_idle(tx, &values)?;
    let hidden = batch::select(
        tx,
        "SELECT DISTINCT workspace_id FROM threads WHERE id IN ({list})
                 AND workspace_id IN (SELECT workspace_id FROM no_project_workspaces)",
        &[],
        &values,
        |row| row.get::<_, Vec<u8>>(0),
    )?;
    for statement in ERASED {
        batch::execute(tx, statement, &[], &values)?;
    }
    tx.execute(
        "DELETE FROM subagent_queue_parents
         WHERE NOT EXISTS (SELECT 1 FROM subagent_queue q
                           WHERE q.parent_thread_id = subagent_queue_parents.parent_thread_id)",
        [],
    )?;
    if let Some(checked) = checked {
        discard_family_checkouts(tx, checked)?;
    }
    crate::no_project::erase_left_behind(tx, &hidden)?;
    crate::external_edits::collect(tx)?;
    Ok(threads)
}
