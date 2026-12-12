//! As threads filhas (H11): a thread de cada subagente do agente externo, ligada à thread mãe pela
//! sessão do subagente, e os turnos em que ele trabalha.
//!
//! A native subagent of the Trama agent (#184) is a child too, with its own thread id and the
//! profile it was started with instead of a session.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::external::SessionId;
use trama_core::{
    CheckoutId, ChildLink, LeaseOwnerId, ModelRef, MutationVersion, Thread, ThreadId, ThreadStatus,
    Timestamp, Turn, TurnId, TurnState, WorkspaceId,
};

use crate::threads::{LastTurn, claim_version, load_thread};
use crate::turns::{TURN_COLUMNS, advance_in, open_turn_with, read_turn};
use crate::{Db, DbError};

/// A filha da mãe para a sessão, se ela já existe.
fn find_child(
    tx: &Transaction<'_>,
    parent: ThreadId,
    session: &SessionId,
) -> Result<Option<ThreadId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT thread_id FROM thread_children
             WHERE parent_thread_id = ?1 AND session_id = ?2",
            params![parent.as_bytes(), session.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.map(|id| ThreadId::from_bytes(&id)).transpose()?)
}

/// A native subagent's link to its parent (#184).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeChild {
    /// The thread that started it, which gets its reports.
    pub parent: ThreadId,
    /// The profile it was started with, such as `worker`.
    pub profile: String,
    /// Whether it works in the parent's live checkout, as the scout does, rather than in its own
    /// isolated copy (L103).
    pub shared: bool,
}

/// The card data of a native child.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct NativeSubagent {
    pub thread: ThreadId,
    pub title: Option<String>,
    pub status: ThreadStatus,
    pub started: bool,
    /// Whether it waits for a slot of the limits, for its first task or a later turn (L104).
    pub queued: bool,
    pub stopped: bool,
}

/// How many native subagents may run at once (L104): below one parent and in the whole instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SubagentLimits {
    pub per_thread: u32,
    pub total: u32,
}

impl SubagentLimits {
    /// Whether a limit of 0 pauses new subagent work.
    pub const fn paused(self) -> bool {
        self.per_thread == 0 || self.total == 0
    }
}

/// The native subagents with a turn running now, in any process of the instance, by parent.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RunningSubagents {
    by_parent: HashMap<ThreadId, u32>,
}

impl RunningSubagents {
    /// How many run in the whole instance.
    pub fn total(&self) -> u32 {
        self.by_parent.values().sum()
    }

    /// How many of the parent's children run.
    pub fn of(&self, parent: ThreadId) -> u32 {
        self.by_parent.get(&parent).copied().unwrap_or(0)
    }

    /// Whether one more child of the parent fits in the limits.
    pub fn admits(&self, parent: ThreadId, limits: SubagentLimits) -> bool {
        self.total() < limits.total && self.of(parent) < limits.per_thread
    }
}

/// The native subagents whose turn is open with its reservation alive at `now`, as the turns
/// that count as working (K04): the turn of a process that died stops counting when its
/// reservation expires.
pub fn running_subagents(
    tx: &Transaction<'_>,
    now: Timestamp,
) -> Result<RunningSubagents, DbError> {
    let unclaimed = i64::try_from(crate::leases::UNCLAIMED_LEASE.as_millis()).unwrap_or(i64::MAX);
    let mut statement = tx.prepare(
        "SELECT c.parent_thread_id, COUNT(DISTINCT t.thread_id) FROM turns t
         JOIN thread_children c ON c.thread_id = t.thread_id
         WHERE c.profile IS NOT NULL AND t.state IN ('pending', 'streaming', 'waiting')
           AND ?1 <= COALESCE(t.lease_expires_at, t.started_at + ?2)
         GROUP BY c.parent_thread_id",
    )?;
    let rows = statement.query_map(params![now.as_millis(), unclaimed], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, u32>(1)?))
    })?;
    let mut by_parent = HashMap::new();
    for row in rows {
        let (parent, running) = row?;
        by_parent.insert(ThreadId::from_bytes(&parent)?, running);
    }
    Ok(RunningSubagents { by_parent })
}

/// The parent of a native subagent's thread, or `None` for any other thread.
pub fn native_parent(tx: &Transaction<'_>, thread: ThreadId) -> Result<Option<ThreadId>, DbError> {
    Ok(native_child_in(tx, thread)?.map(|child| child.parent))
}

/// The parent, the profile and the checkout of a native subagent's thread, or `None` for any
/// other thread.
pub fn native_child_in(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<Option<NativeChild>, DbError> {
    tx.query_row(
        "SELECT parent_thread_id, profile, shared_checkout FROM thread_children
         WHERE thread_id = ?1 AND profile IS NOT NULL",
        [thread.as_bytes()],
        |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
            ))
        },
    )
    .optional()?
    .map(|(parent, profile, shared)| {
        Ok(NativeChild {
            parent: ThreadId::from_bytes(&parent)?,
            profile,
            shared,
        })
    })
    .transpose()
}

/// The thread whose checkout supplies the working tree, through any chain of shared subagents.
pub fn checkout_owner(tx: &Transaction<'_>, thread: ThreadId) -> Result<ThreadId, DbError> {
    let id: Vec<u8> = tx.query_row(
        "WITH RECURSIVE owners (id, depth) AS (
             SELECT ?1, 0
             UNION ALL
             SELECT c.parent_thread_id, owners.depth + 1 FROM thread_children c
             JOIN owners ON c.thread_id = owners.id WHERE c.shared_checkout = 1
         ) SELECT id FROM owners ORDER BY depth DESC LIMIT 1",
        [thread.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(ThreadId::from_bytes(&id)?)
}

const SHARED_DESCENDANTS: &str = "WITH RECURSIVE shared (id) AS (
    SELECT ?1
    UNION ALL
    SELECT c.thread_id FROM thread_children c
    JOIN shared ON c.parent_thread_id = shared.id WHERE c.shared_checkout = 1
)";

/// Change the checkout of its owner and of the subagents sharing it, in the same transaction.
pub fn move_checkout(
    tx: &Transaction<'_>,
    thread: ThreadId,
    checkout: CheckoutId,
) -> Result<(), DbError> {
    tx.execute(
        &format!("{SHARED_DESCENDANTS} UPDATE threads SET checkout_id = ?2 WHERE id IN (SELECT id FROM shared)"),
        params![thread.as_bytes(), checkout.as_bytes()],
    )?;
    Ok(())
}

/// Whether a shared descendant is using the checkout with a live turn reservation.
pub fn shared_checkout_working(
    tx: &Transaction<'_>,
    thread: ThreadId,
    now: Timestamp,
) -> Result<bool, DbError> {
    let mut statement = tx.prepare(&format!(
        "{SHARED_DESCENDANTS} SELECT id FROM shared WHERE id <> ?1"
    ))?;
    let rows = statement.query_map([thread.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
    let threads = rows
        .map(|row| Ok(ThreadId::from_bytes(&row?)?))
        .collect::<Result<Vec<_>, DbError>>()?;
    crate::open_turns::any_working(tx, &threads, now)
}

/// The thread of a native subagent to create.
struct NewNativeChild<'a> {
    parent: ThreadId,
    profile: &'a str,
    shared: bool,
    title: Option<&'a str>,
}

impl NewNativeChild<'_> {
    fn insert(
        &self,
        tx: &Transaction<'_>,
        (expected, now): (MutationVersion, Timestamp),
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        let mother = load_thread(tx, self.parent)?;
        claim_version(tx, self.parent, expected, now)?;
        let id = ThreadId::new();
        tx.execute(
            "INSERT INTO threads (id, workspace_id, checkout_id, title, archived,
             mutation_version, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 0, 0, ?5, ?5)",
            params![
                id.as_bytes(),
                mother.workspace_id.as_bytes(),
                mother.checkout_id.as_bytes(),
                self.title,
                now.as_millis()
            ],
        )?;
        tx.execute(
            "INSERT INTO thread_children
                 (thread_id, parent_thread_id, profile, shared_checkout, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![
                id.as_bytes(),
                self.parent.as_bytes(),
                self.profile,
                self.shared,
                now.as_millis()
            ],
        )?;
        crate::compaction_modes::store_automatic_default(tx, id, automatic)?;
        load_thread(tx, id)
    }
}

impl Db {
    /// A thread filha do subagente `session` da thread mãe: a que já existe, ou uma nova, sem
    /// título, no workspace e no checkout da mãe e ligada a ela. Só a criação conta como mutação
    /// da mãe.
    pub fn child_thread(
        &mut self,
        parent: ThreadId,
        session: &SessionId,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.ensure_child_thread(parent, session, expected, None)
            .map(|(thread, _)| thread)
    }

    /// Returns the child and whether this transaction created it.
    pub fn ensure_child_thread(
        &mut self,
        parent: ThreadId,
        session: &SessionId,
        expected: MutationVersion,
        automatic: Option<bool>,
    ) -> Result<(Thread, bool), DbError> {
        self.write_new_thread(|tx, clock| {
            if let Some(child) = find_child(tx, parent, session)? {
                return Ok(((load_thread(tx, child)?, false), None));
            }
            let now = clock.now();
            let mother = load_thread(tx, parent)?;
            claim_version(tx, parent, expected, now)?;
            let id = ThreadId::new();
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, archived, mutation_version,
                 created_at, updated_at) VALUES (?1, ?2, ?3, 0, 0, ?4, ?4)",
                params![
                    id.as_bytes(),
                    mother.workspace_id.as_bytes(),
                    mother.checkout_id.as_bytes(),
                    now.as_millis()
                ],
            )?;
            tx.execute(
                "INSERT INTO thread_children (thread_id, parent_thread_id, session_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id.as_bytes(),
                    parent.as_bytes(),
                    session.as_str(),
                    now.as_millis()
                ],
            )?;
            crate::compaction_modes::store_automatic_default(tx, id, automatic)?;
            Ok(((load_thread(tx, id)?, true), Some(id)))
        })
    }

    /// As ligações das threads filhas do workspace, das filhas mais antigas para as mais novas.
    pub fn child_links(&self, workspace: WorkspaceId) -> Result<Vec<ChildLink>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT c.thread_id, c.parent_thread_id, c.session_id FROM thread_children c
                 JOIN threads t ON t.id = c.thread_id
                 WHERE t.workspace_id = ?1 AND c.session_id IS NOT NULL
                 ORDER BY t.created_at, t.id",
            )?;
            let rows = statement.query_map([workspace.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.map(|row| {
                let (thread, parent, session) = row?;
                Ok(ChildLink {
                    thread_id: ThreadId::from_bytes(&thread)?,
                    parent_id: ThreadId::from_bytes(&parent)?,
                    session_id: SessionId::new(session),
                })
            })
            .collect()
        })
    }

    /// A thread's parent when the runtime created it for a subagent.
    pub fn subagent_parent(&self, thread: ThreadId) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT parent_thread_id FROM thread_children WHERE thread_id = ?1",
                [thread.as_bytes()],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|parent| ThreadId::from_bytes(&parent))
            .transpose()
            .map_err(DbError::from)
        })
    }

    /// The child thread of the subagent `session` below `parent`, if it exists (#169).
    pub fn subagent_thread(
        &self,
        parent: ThreadId,
        session: &SessionId,
    ) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| find_child(tx, parent, session))
    }

    /// The parent of a subagent's thread and the subagent's session (#169).
    pub fn subagent_session(
        &self,
        thread: ThreadId,
    ) -> Result<Option<(ThreadId, SessionId)>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT parent_thread_id, session_id FROM thread_children
                 WHERE thread_id = ?1 AND session_id IS NOT NULL",
                [thread.as_bytes()],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(parent, session)| Ok((ThreadId::from_bytes(&parent)?, SessionId::new(session))))
            .transpose()
        })
    }

    /// Creates the thread of a native subagent of `parent` (#184): a new thread in the parent's
    /// workspace and checkout, with the title, linked to the parent with the profile it starts
    /// with and whether that profile shares the parent's checkout (#185). Creating it counts as a
    /// mutation of the parent.
    pub fn create_native_child(
        &mut self,
        parent: ThreadId,
        profile: &str,
        shared: bool,
        title: Option<&str>,
        expected: MutationVersion,
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        self.write_new_thread(|tx, clock| {
            let child = NewNativeChild {
                parent,
                profile,
                shared,
                title,
            };
            let thread = child.insert(tx, (expected, clock.now()), automatic)?;
            let id = thread.id;
            Ok((thread, Some(id)))
        })
    }

    /// Creates the thread of a native subagent whose isolated checkout is still to be made
    /// (L120): the child and its first task, queued as `isolating` and claimed by `owner` for
    /// `ttl`, in one write, so a process that goes down while it makes the copy leaves the child
    /// for the recovery to end as failed, not waiting for ever.
    pub fn create_isolating_native_child(
        &mut self,
        (parent, profile, title): (ThreadId, &str, Option<&str>),
        (prompt, model): (&str, &ModelRef),
        (owner, ttl): (LeaseOwnerId, std::time::Duration),
        expected: MutationVersion,
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        let prompt = self.redacted_text(prompt);
        self.write_new_thread(|tx, clock| {
            let now = clock.now();
            let new = NewNativeChild {
                parent,
                profile,
                shared: false,
                title,
            };
            let child = new.insert(tx, (expected, now), automatic)?;
            crate::subagent_queue::queue_isolating_in(
                tx,
                (child.id, parent),
                (&prompt, model),
                (owner, crate::leases::after(now, ttl)),
                now,
            )?;
            let id = child.id;
            Ok((child, Some(id)))
        })
    }

    /// The parent and the profile of a native subagent's thread, or `None` for any other thread.
    pub fn native_child(&self, thread: ThreadId) -> Result<Option<NativeChild>, DbError> {
        self.read(|tx| native_child_in(tx, thread))
    }

    /// Whether `thread` is a child of `ancestor`, or a child of one of its children, and so on
    /// (#187).
    pub fn is_descendant(&self, ancestor: ThreadId, thread: ThreadId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "WITH RECURSIVE up(id) AS (
                     SELECT parent_thread_id FROM thread_children WHERE thread_id = ?1
                     UNION
                     SELECT c.parent_thread_id FROM thread_children c JOIN up ON c.thread_id = up.id
                 )
                 SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
                params![thread.as_bytes(), ancestor.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// The threads of the native subagents of `parent`, the oldest first.
    pub fn native_children(&self, parent: ThreadId) -> Result<Vec<ThreadId>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT c.thread_id FROM thread_children c JOIN threads t ON t.id = c.thread_id
                 WHERE c.parent_thread_id = ?1 AND c.profile IS NOT NULL
                 ORDER BY t.created_at, t.id",
            )?;
            let rows = statement.query_map([parent.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
            rows.map(|id| Ok(ThreadId::from_bytes(&id?)?)).collect()
        })
    }

    /// Reads every native child's title and latest turn in one snapshot.
    pub fn native_subagents(&self, parent: ThreadId) -> Result<Vec<NativeSubagent>, DbError> {
        self.read(|tx| {
            let bind = [parent.as_bytes()];
            let mut turns = tx.prepare(&format!(
                "SELECT {TURN_COLUMNS} FROM turns WHERE id IN (
                    SELECT (SELECT t.id FROM turns t WHERE t.thread_id = c.thread_id
                            AND NOT EXISTS (SELECT 1 FROM imported_segments i
                                WHERE i.thread_id = t.thread_id AND i.turn_id = t.id
                                AND i.source_key = ?2)
                            ORDER BY t.turn_index DESC LIMIT 1)
                    FROM thread_children c WHERE c.parent_thread_id = ?1 AND c.profile IS NOT NULL
                 )"
            ))?;
            let mut latest: HashMap<_, _> = turns
                .query_map(
                    params![parent.as_bytes(), crate::ACP_SESSION_NOTICE_KEY],
                    read_turn,
                )?
                .map(|row| {
                    let turn = row?;
                    Ok::<_, DbError>((turn.thread()?, LastTurn::of(Some(&turn))?))
                })
                .collect::<Result<_, _>>()?;
            let queued = crate::subagent_queue::queued_threads(tx)?;
            let mut children = tx.prepare(
                "SELECT t.id, t.title FROM thread_children c JOIN threads t ON t.id = c.thread_id
                 WHERE c.parent_thread_id = ?1 AND c.profile IS NOT NULL
                 ORDER BY t.created_at, t.id",
            )?;
            children
                .query_map(bind, |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get(1)?)))?
                .map(|row| {
                    let (id, title) = row?;
                    let thread = ThreadId::from_bytes(&id)?;
                    let state = match latest.remove(&thread) {
                        Some(state) => state,
                        None => LastTurn::of(None)?,
                    };
                    Ok(NativeSubagent {
                        thread,
                        title,
                        status: state.status,
                        started: state.started,
                        queued: queued.contains(&thread),
                        stopped: state.stopped,
                    })
                })
                .collect()
        })
    }

    /// The native subagents with a turn running now, in any process of the instance (L104).
    pub fn running_subagents(&self) -> Result<RunningSubagents, DbError> {
        let now = self.now();
        self.read(|tx| running_subagents(tx, now))
    }

    /// The parent waiting for this turn's report, if any.
    pub fn native_report_parent(&self, turn: TurnId) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT c.parent_thread_id FROM turns AS t
                 JOIN thread_children AS c ON c.thread_id = t.thread_id
                 WHERE t.id = ?1 AND t.native_report_pending = 1",
                [turn.as_bytes()],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|parent| ThreadId::from_bytes(&parent))
            .transpose()
            .map_err(DbError::from)
        })
    }

    /// Abre na thread filha um turno sem mensagem da pessoa, já em `streaming`, para o trabalho do
    /// subagente. Como todo turno, ele não abre se a thread tem um turno aberto.
    pub fn start_child_turn(
        &mut self,
        thread: ThreadId,
        model: &ModelRef,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let (turn, _) = open_turn_with(tx, thread, model, &[], now)?;
            advance_in(tx, turn.id, &TurnState::Streaming, None, expected, now)
        })
    }
}
