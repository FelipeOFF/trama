//! The global queue of the native subagents (#189, L113): the children that wait for a slot of the
//! limits (L104) wait in the database, so every process of the instance admits from the same
//! queue, and a child does not depend on the process that queued it.
//!
//! A child waits with its first task, the prompt and the model its parent asked for, or, once it
//! ran, for the prompts waiting in its own queue. The process that queued it claims it while it
//! lives and renews the claim; a child whose claim lapsed, as the one of a process that went down,
//! is left to any process.
//!
//! The slots rotate between the parents, as the reference's `admit_turns` does: the parents are
//! served in `position` order, each with its oldest child first, and the admission of a child sends
//! its parent and the parents before it, which did not fit, to the back (`rotate_left`).

use std::time::Duration;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{FailureCategory, LeaseOwnerId, ModelRef, ThreadId, Timestamp, TurnId, TurnState};

use crate::leases::{UNCLAIMED_LEASE, after};
use crate::stored::parse;
use crate::threads::{claim_version, load_thread};
use crate::turns::{advance_in, expect_native_report, load_turn, open_turn_with, set_turn_state};
use crate::{Db, DbError};

/// The state of a turn whose start failed, with why.
const fn start_failure(reason: String) -> TurnState {
    TurnState::Failed {
        category: FailureCategory::Internal,
        message: reason,
        resume_at: None,
    }
}

/// A child waiting for a slot of the limits.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedSubagent {
    pub child: ThreadId,
    pub parent: ThreadId,
    /// The first task, or `None` when the child waits to run the prompts of its own queue.
    pub task: Option<QueuedTask>,
    /// For follow-up work, the turn that preceded this entry in the queue.
    pub previous: Option<TurnId>,
    /// The process that claims it, while the claim lasts.
    pub owner: Option<LeaseOwnerId>,
}

impl QueuedSubagent {
    /// Whether `owner` may admit the child: its own, or one nobody claims any more.
    pub fn admissible_by(&self, owner: LeaseOwnerId) -> bool {
        self.owner.is_none_or(|claimed| claimed == owner)
    }
}

/// The first task of a queued child.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct QueuedTask {
    pub prompt: String,
    pub model: ModelRef,
}

/// Who claims a child queued now, and until when; `None` leaves it to any process.
pub type Claim = Option<(LeaseOwnerId, Timestamp)>;

/// Queues `child` of `parent`, with its first task or for the prompts of its own queue. A child
/// already queued keeps its place and its task; only a lapsed claim passes to `claim`.
pub fn queue_in(
    tx: &Transaction<'_>,
    (child, parent): (ThreadId, ThreadId),
    task: Option<(&str, &ModelRef)>,
    claim: Claim,
    now: Timestamp,
) -> Result<(), DbError> {
    let (owner, expires_at) = match claim {
        Some((owner, expires_at)) => (Some(owner), expires_at),
        None => (None, now),
    };
    tx.execute(
        "INSERT INTO subagent_queue (thread_id, parent_thread_id, seq, task, provider_id,
             model_id, model_effort, owner, owner_expires_at, queued_at)
         VALUES (?1, ?2, (SELECT COALESCE(MAX(seq), 0) + 1 FROM subagent_queue),
                 ?3, ?4, ?5, ?6, ?7, ?8, ?9)
         ON CONFLICT (thread_id) DO UPDATE
             SET owner = excluded.owner, owner_expires_at = excluded.owner_expires_at
             WHERE subagent_queue.owner IS NULL OR subagent_queue.owner_expires_at < ?9",
        params![
            child.as_bytes(),
            parent.as_bytes(),
            task.map(|(prompt, _)| prompt),
            task.map(|(_, model)| model.provider_id.as_str()),
            task.map(|(_, model)| model.model_id.as_str()),
            task.and_then(|(_, model)| model.effort.map(trama_core::Effort::as_str)),
            owner.as_ref().map(LeaseOwnerId::as_bytes),
            expires_at.as_millis(),
            now.as_millis()
        ],
    )?;
    tx.execute(
        "INSERT OR IGNORE INTO subagent_queue_parents (parent_thread_id, position)
         VALUES (?1, (SELECT COALESCE(MAX(position), 0) + 1 FROM subagent_queue_parents))",
        [parent.as_bytes()],
    )?;
    Ok(())
}

/// Queues a native child for the prompts of its own queue, claimed by the owner of the turn that
/// left them while its reservation lasts (H10): the turn of a process that went down leaves the
/// child to any process.
pub fn queue_resume_in(
    tx: &Transaction<'_>,
    (child, parent): (ThreadId, ThreadId),
    ended: TurnId,
    now: Timestamp,
) -> Result<(), DbError> {
    let claim = crate::leases::lease_of(tx, ended)?
        .filter(|lease| now <= lease.expires_at)
        .map(|lease| (lease.owner, after(now, UNCLAIMED_LEASE)));
    queue_in(tx, (child, parent), None, claim, now)
}

/// Whether any child is already waiting for a slot.
pub fn has_waiting(tx: &Transaction<'_>) -> Result<bool, DbError> {
    Ok(
        tx.query_row("SELECT EXISTS (SELECT 1 FROM subagent_queue)", [], |row| {
            row.get(0)
        })?,
    )
}

/// Whether this worker can take the queued work, if the entry is still present.
pub fn can_admit(
    tx: &Transaction<'_>,
    child: ThreadId,
    owner: LeaseOwnerId,
    now: Timestamp,
) -> Result<Option<bool>, DbError> {
    Ok(tx
        .query_row(
            "SELECT owner IS NULL OR owner = ?2 OR owner_expires_at < ?3
         FROM subagent_queue WHERE thread_id = ?1",
            params![child.as_bytes(), owner.as_bytes(), now.as_millis()],
            |row| row.get(0),
        )
        .optional()?)
}

/// Takes the child admitted out of the queue and rotates the parents: the child's parent and the
/// parents before it go to the back, in their order, and a parent with no child left leaves.
/// Returns whether the child was queued.
pub fn take_in(tx: &Transaction<'_>, child: ThreadId) -> Result<bool, DbError> {
    let Some((parent, position)) = place(tx, child)? else {
        return Ok(false);
    };
    tx.execute(
        "DELETE FROM subagent_queue WHERE thread_id = ?1",
        [child.as_bytes()],
    )?;
    leave_if_empty(tx, parent)?;
    tx.execute(
        "WITH rotated AS MATERIALIZED (
             SELECT parent_thread_id, ROW_NUMBER() OVER (ORDER BY position <= ?1, position) AS next
             FROM subagent_queue_parents
         )
         UPDATE subagent_queue_parents SET position = rotated.next
         FROM rotated WHERE subagent_queue_parents.parent_thread_id = rotated.parent_thread_id",
        [position],
    )?;
    Ok(true)
}

/// Takes the child out of the queue: served, when `admitted`, or as one that will not start.
pub fn settle_in(tx: &Transaction<'_>, child: ThreadId, admitted: bool) -> Result<(), DbError> {
    if admitted {
        take_in(tx, child)?;
    } else {
        drop_in(tx, child)?;
    }
    Ok(())
}

/// Takes the child out of the queue without serving its parent, as a child that will not start.
pub fn drop_in(tx: &Transaction<'_>, child: ThreadId) -> Result<(), DbError> {
    if let Some((parent, _)) = place(tx, child)? {
        tx.execute(
            "DELETE FROM subagent_queue WHERE thread_id = ?1",
            [child.as_bytes()],
        )?;
        leave_if_empty(tx, parent)?;
    }
    Ok(())
}

/// The child's parent and the parent's position, when the child is queued.
fn place(tx: &Transaction<'_>, child: ThreadId) -> Result<Option<(Vec<u8>, i64)>, DbError> {
    Ok(tx
        .query_row(
            "SELECT q.parent_thread_id, p.position FROM subagent_queue q
             JOIN subagent_queue_parents p ON p.parent_thread_id = q.parent_thread_id
             WHERE q.thread_id = ?1",
            [child.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?)
}

/// Removes the parent from the rotation when no child of it waits; returns whether it did.
fn leave_if_empty(tx: &Transaction<'_>, parent: Vec<u8>) -> Result<bool, DbError> {
    Ok(tx.execute(
        "DELETE FROM subagent_queue_parents WHERE parent_thread_id = ?1
         AND NOT EXISTS (SELECT 1 FROM subagent_queue WHERE parent_thread_id = ?1)",
        [parent],
    )? > 0)
}

type QueuedRow = (
    Vec<u8>,
    Vec<u8>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<Vec<u8>>,
    i64,
    Option<Vec<u8>>,
);

fn queued(row: QueuedRow, now: Timestamp) -> Result<QueuedSubagent, DbError> {
    let (child, parent, prompt, provider, model, effort, owner, expires_at, previous) = row;
    let task = match (prompt, provider, model) {
        (Some(prompt), Some(provider_id), Some(model_id)) => Some(QueuedTask {
            prompt,
            model: ModelRef {
                provider_id,
                model_id,
                effort: effort
                    .as_deref()
                    .map(|effort| parse("subagent_queue.model_effort", effort))
                    .transpose()?,
            },
        }),
        _ => None,
    };
    let owner = match owner {
        Some(owner) if now.as_millis() <= expires_at => Some(LeaseOwnerId::from_bytes(&owner)?),
        _ => None,
    };
    Ok(QueuedSubagent {
        child: ThreadId::from_bytes(&child)?,
        parent: ThreadId::from_bytes(&parent)?,
        task,
        previous: previous.as_deref().map(TurnId::from_bytes).transpose()?,
        owner,
    })
}

impl Db {
    /// Queues the first task of a native child (L104, L113), claimed by `owner` for `ttl`.
    pub fn queue_native_task(
        &mut self,
        child: ThreadId,
        prompt: &str,
        model: &ModelRef,
        (owner, ttl): (LeaseOwnerId, Duration),
    ) -> Result<(), DbError> {
        let prompt = self.redacted_text(prompt);
        self.write(|tx, clock| {
            let parent =
                crate::children::native_parent(tx, child)?.ok_or_else(|| DbError::NotFound {
                    entity: "subagent",
                    id: child.to_string(),
                })?;
            let now = clock.now();
            queue_in(
                tx,
                (child, parent),
                Some((&prompt, model)),
                Some((owner, after(now, ttl))),
                now,
            )
        })
    }

    /// The children waiting for a slot, in the order the slots go to them: the parents in their
    /// turn, each with its oldest child first.
    pub fn subagent_queue(&self) -> Result<Vec<QueuedSubagent>, DbError> {
        let now = self.now();
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT q.thread_id, q.parent_thread_id, q.task, q.provider_id, q.model_id,
                        q.model_effort, q.owner, q.owner_expires_at,
                        CASE WHEN q.task IS NULL THEN (
                            SELECT id FROM turns WHERE thread_id = q.thread_id
                            ORDER BY turn_index DESC LIMIT 1
                        ) END
                 FROM subagent_queue q
                 JOIN subagent_queue_parents p ON p.parent_thread_id = q.parent_thread_id
                 ORDER BY p.position, q.seq",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                    row.get(6)?,
                    row.get(7)?,
                    row.get(8)?,
                ))
            })?;
            rows.map(|row| queued(row?, now)).collect()
        })
    }

    /// Renews the claim of `owner` on the children it queued for `ttl`, and says how many it
    /// claims.
    pub fn renew_subagent_claims(
        &mut self,
        owner: LeaseOwnerId,
        ttl: Duration,
    ) -> Result<usize, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            Ok(tx.execute(
                "UPDATE subagent_queue SET owner_expires_at = ?2
                 WHERE owner = ?1 AND owner_expires_at >= ?3",
                params![
                    owner.as_bytes(),
                    after(now, ttl).as_millis(),
                    now.as_millis()
                ],
            )?)
        })
    }

    /// Reserves the entry observed by a worker before it prepares work left by another process.
    pub fn claim_queued_subagent(
        &mut self,
        child: ThreadId,
        previous: Option<TurnId>,
        (owner, ttl): (LeaseOwnerId, Duration),
    ) -> Result<bool, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let eligible = match previous {
                Some(previous) => {
                    crate::turns::can_resume_subagent(tx, child, (previous, owner), now)?
                }
                None => {
                    can_admit(tx, child, owner, now)? == Some(true)
                        && !crate::turns::has_turns(tx, child)?
                }
            };
            if !eligible {
                return Ok(false);
            }
            let changed = tx.execute(
                "UPDATE subagent_queue SET owner = ?2, owner_expires_at = ?3 WHERE thread_id = ?1",
                params![
                    child.as_bytes(),
                    owner.as_bytes(),
                    after(now, ttl).as_millis()
                ],
            )?;
            Ok(changed == 1)
        })
    }

    /// Ends `turn`, which a start opened in a native child and could not run, as failed with
    /// `reason`. With `report`, the turn keeps the report its parent waits for; without it, as
    /// for a spawn that tells the parent itself, the parent gets none. Returns the turn when it
    /// was still open and owes the parent a report.
    pub fn fail_opened_native_turn(
        &mut self,
        turn: TurnId,
        reason: &str,
        report: bool,
    ) -> Result<Option<TurnId>, DbError> {
        let failed = start_failure(self.redacted_text(reason));
        self.write(|tx, clock| {
            let opened = load_turn(tx, turn)?;
            if !opened.state.is_open() {
                return Ok(None);
            }
            let version = load_thread(tx, opened.thread_id)?.mutation_version;
            let ended = advance_in(tx, turn, &failed, None, version, clock.now())?;
            if matches!(ended.state, TurnState::Failed { .. }) {
                crate::turns::mark_native_start_failed(tx, turn)?;
            }
            if !report {
                tx.execute(
                    "UPDATE turns SET native_report_pending = 0 WHERE id = ?1",
                    [turn.as_bytes()],
                )?;
            }
            let pending: bool = tx.query_row(
                "SELECT native_report_pending FROM turns WHERE id = ?1",
                [turn.as_bytes()],
                |row| row.get(0),
            )?;
            Ok(pending.then_some(turn))
        })
    }

    /// Ends the prompts waiting in a native child's queue that could not start, when one of them
    /// owes its parent a report: they go into a turn, failed with `reason`, which keeps the report.
    /// The child leaves the queue either way. Returns the failed turn.
    pub fn fail_queued_native_prompts(
        &mut self,
        child: ThreadId,
        (previous, owner): (TurnId, LeaseOwnerId),
        reason: &str,
    ) -> Result<Option<TurnId>, DbError> {
        let failed = start_failure(self.redacted_text(reason));
        self.write(|tx, clock| {
            let now = clock.now();
            if !crate::turns::can_resume_subagent(tx, child, (previous, owner), now)? {
                return Ok(None);
            }
            drop_in(tx, child)?;
            let owed: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM queued_messages
                                WHERE thread_id = ?1 AND native_report_pending = 1)",
                [child.as_bytes()],
                |row| row.get(0),
            )?;
            if !owed {
                return Ok(None);
            }
            let model = load_turn(tx, previous)?.model;
            let version = load_thread(tx, child)?.mutation_version;
            claim_version(tx, child, version, now)?;
            let (queue, _) = crate::queue::take_queue(tx, child)?;
            let (turn, _) = open_turn_with(tx, child, &model, &queue, now)?;
            set_turn_state(tx, turn.id, &failed, None, now)?;
            crate::turns::mark_native_start_failed(tx, turn.id)?;
            expect_native_report(tx, turn.id)?;
            Ok(Some(turn.id))
        })
    }

    /// Whether the child still owes its parent work: it waits in the queue, or a turn of it owes
    /// the parent a report not delivered yet.
    pub fn native_work_pending(&self, child: ThreadId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM subagent_queue WHERE thread_id = ?1)
                     OR EXISTS (SELECT 1 FROM turns
                                WHERE thread_id = ?1 AND native_report_pending = 1)",
                [child.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// Whether this worker still holds a live claim on any queued child.
    pub fn claimed_subagent_work_pending(&self, owner: LeaseOwnerId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM subagent_queue
                                WHERE owner = ?1 AND owner_expires_at >= ?2)",
                params![owner.as_bytes(), self.now().as_millis()],
                |row| row.get(0),
            )?)
        })
    }

    /// Whether any tracked child owes work or any tracked parent is still running.
    pub fn tracked_subagent_work_pending(
        &self,
        tracked: &[(ThreadId, ThreadId)],
    ) -> Result<bool, DbError> {
        self.read(|tx| {
            let children: Vec<&dyn ToSql> = tracked
                .iter()
                .map(|(child, _)| child.as_bytes() as &dyn ToSql)
                .collect();
            let children_pending = crate::batch::select(
                tx,
                "WITH tracked AS (SELECT id FROM threads WHERE id IN ({list}))
                 SELECT EXISTS (SELECT 1 FROM tracked c JOIN subagent_queue q ON q.thread_id = c.id)
                     OR EXISTS (SELECT 1 FROM tracked c JOIN turns t ON t.thread_id = c.id
                                WHERE t.native_report_pending = 1)",
                &[],
                &children,
                |row| row.get(0),
            )?;
            if children_pending.contains(&true) {
                return Ok(true);
            }
            let parents: Vec<&dyn ToSql> = tracked
                .iter()
                .map(|(_, parent)| parent.as_bytes() as &dyn ToSql)
                .collect();
            let parents_running = crate::batch::select(
                tx,
                "SELECT EXISTS (SELECT 1 FROM turns
                                WHERE finished_at IS NULL AND thread_id IN ({list}))",
                &[],
                &parents,
                |row| row.get(0),
            )?;
            Ok(parents_running.contains(&true))
        })
    }

    /// The finished turns of native children whose report no process delivered `grace` after
    /// they ended, as the ones of a process that went down between the end and the delivery.
    pub fn undelivered_native_reports(&self, grace: Duration) -> Result<Vec<TurnId>, DbError> {
        let now = self.now();
        let grace = i64::try_from(grace.as_millis()).unwrap_or(i64::MAX);
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT t.id FROM turns t JOIN thread_children c ON c.thread_id = t.thread_id
                 WHERE c.profile IS NOT NULL AND t.native_report_pending = 1
                   AND t.finished_at IS NOT NULL AND t.finished_at + ?2 < ?1
                 ORDER BY t.finished_at",
            )?;
            let rows = statement.query_map(params![now.as_millis(), grace], |row| {
                row.get::<_, Vec<u8>>(0)
            })?;
            rows.map(|id| Ok(TurnId::from_bytes(&id?)?)).collect()
        })
    }

    /// The native children whose open turn lost its reservation (H10), as the turn of a process
    /// that went down.
    pub fn expired_native_turns(&self) -> Result<Vec<ThreadId>, DbError> {
        let now = self.now();
        let unclaimed = i64::try_from(UNCLAIMED_LEASE.as_millis()).unwrap_or(i64::MAX);
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT t.thread_id FROM turns t JOIN thread_children c ON c.thread_id = t.thread_id
                 WHERE c.profile IS NOT NULL AND t.finished_at IS NULL
                   AND COALESCE(t.lease_expires_at, t.started_at + ?2) < ?1",
            )?;
            let rows = statement.query_map(params![now.as_millis(), unclaimed], |row| {
                row.get::<_, Vec<u8>>(0)
            })?;
            rows.map(|id| Ok(ThreadId::from_bytes(&id?)?)).collect()
        })
    }
}
