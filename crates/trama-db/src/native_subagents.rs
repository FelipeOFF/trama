//! The turns of the native subagents (#170): the delegated task that opens a child's first
//! turn, the prompts that wait for a slot of the limits (L104, L113, L122), the stop the person
//! or a parent agent asks for (#187), the report a child's turn owes its parent (L105) and the
//! start that failed. The turns themselves are the ones of [`crate::turns`].

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    ContentBlock, LeaseOwnerId, ModelRef, MutationVersion, QueuedMessage, ThreadId, Timestamp,
    Turn, TurnId, TurnState,
};

use crate::children::SubagentLimits;
use crate::leases::{UNCLAIMED_LEASE, after, write_lease};
use crate::queue::{enqueue, take_queue};
use crate::stored::unknown;
use crate::threads::{claim_version, load_thread};
use crate::turns::{
    Submitted, ensure_accepts_prompt, has_turns, load_turn, open_turn_id, open_turn_with,
    set_turn_state, submit_in,
};
use crate::{Db, DbError, QueuePriority};

pub fn clear_queued_native_stop(tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE thread_children SET native_start_stop_by_agent = NULL
         WHERE thread_id = ?1 AND native_start_stop_by_agent IS NOT NULL",
        [thread.as_bytes()],
    )?;
    Ok(())
}

pub fn carry_queued_native_stop(
    tx: &Transaction<'_>,
    child: ThreadId,
    turn: TurnId,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_report_pending = 1, native_stop_by_agent = (
            SELECT native_start_stop_by_agent FROM thread_children WHERE thread_id = ?1
         ) WHERE id = ?2 AND EXISTS (SELECT 1 FROM thread_children
                                      WHERE thread_id = ?1 AND native_start_stop_by_agent IS NOT NULL)",
        params![child.as_bytes(), turn.as_bytes()],
    )?;
    clear_queued_native_stop(tx, child)
}

pub fn record_unstarted_native_outcome(
    tx: &Transaction<'_>,
    turn: &Turn,
    state: &TurnState,
    now: Timestamp,
) -> Result<(), DbError> {
    set_turn_state(tx, turn.id, state, None, now)?;
    if matches!(state, TurnState::Failed { .. }) {
        mark_native_start_failed(tx, turn.id)?;
        clear_queued_native_stop(tx, turn.thread_id)
    } else {
        carry_queued_native_stop(tx, turn.thread_id, turn.id)
    }
}

/// Opens a native child's first turn with its task, reserved for `owner`, owing its parent the
/// report and with any stop requested while it waited.
pub fn open_native_task(
    tx: &Transaction<'_>,
    child: ThreadId,
    content: Vec<ContentBlock>,
    model: &ModelRef,
    (expected, owner, now): (MutationVersion, LeaseOwnerId, Timestamp),
) -> Result<Submitted, DbError> {
    let current = load_thread(tx, child)?;
    ensure_accepts_prompt(tx, &current)?;
    claim_version(tx, child, expected, now)?;
    // The first assignment precedes messages queued while the child waited.
    let (turn, mut messages) = open_turn_with(tx, child, model, &[content], now)?;
    let message = messages
        .pop()
        .ok_or_else(|| unknown("messages", "the task has no prompt"))?;
    write_lease(tx, turn.id, owner, after(now, UNCLAIMED_LEASE))?;
    expect_native_report(tx, turn.id)?;
    // A stop can arrive after the scheduler inspected the queue, before this transaction.
    carry_queued_native_stop(tx, child, turn.id)?;
    Ok(Submitted::Started {
        turn: Box::new(turn),
        message: Box::new(message),
    })
}

pub struct NativePromptWrite {
    thread: ThreadId,
    content: Vec<ContentBlock>,
    expected: MutationVersion,
    report: bool,
    now: Timestamp,
}

impl NativePromptWrite {
    /// Leaves the prompt in the child's queue when it cannot open the child's turn now: the
    /// child has no first turn yet, and the prompt waits for it (L122), or a slot of the limits
    /// is not free for it, as when the running children fill a limit or other children wait in
    /// the queue before it (L113). A deferred prompt queues the child for a slot, claimed by
    /// `owner`.
    fn defer(
        &self,
        tx: &Transaction<'_>,
        parent: ThreadId,
        (limits, model): (SubagentLimits, &ModelRef),
        owner: LeaseOwnerId,
    ) -> Result<Option<NativePrompt>, DbError> {
        if open_turn_id(tx, self.thread)?.is_some() {
            return Ok(None);
        }
        let has_turns = has_turns(tx, self.thread)?;
        if !has_turns && !has_native_edit(tx, self.thread)? {
            return Ok(Some(NativePrompt::Submitted(Submitted::Queued(
                self.enqueue(tx)?,
            ))));
        }
        if !crate::subagent_queue::slot_free(tx, parent, limits, self.now)? {
            let message = self.enqueue(tx)?;
            let needs_model =
                !has_turns && crate::subagent_queue::entry_model(tx, self.thread)?.is_none();
            let entry = crate::subagent_queue::Entry {
                model: needs_model.then_some(model),
                ..crate::subagent_queue::Entry::default()
            };
            crate::subagent_queue::queue_entry_in(
                tx,
                (self.thread, parent),
                entry,
                Some((owner, after(self.now, UNCLAIMED_LEASE))),
                self.now,
            )?;
            return Ok(Some(NativePrompt::Deferred(message)));
        }
        Ok(None)
    }

    fn enqueue(&self, tx: &Transaction<'_>) -> Result<QueuedMessage, DbError> {
        ensure_accepts_prompt(tx, &load_thread(tx, self.thread)?)?;
        claim_version(tx, self.thread, self.expected, self.now)?;
        let message = enqueue(tx, self.thread, &self.content, self.now)?;
        if self.report {
            expect_queued_report(tx, &message)?;
        }
        Ok(message)
    }

    fn submit(
        self,
        tx: &Transaction<'_>,
        model: &ModelRef,
        owner: LeaseOwnerId,
    ) -> Result<Submitted, DbError> {
        let submitted = submit_in(
            tx,
            self.thread,
            self.content,
            model,
            self.expected,
            Some(owner),
            self.now,
        )?;
        if self.report {
            match &submitted {
                Submitted::Started { turn, .. } => expect_native_report(tx, turn.id)?,
                Submitted::Queued(message) => expect_queued_report(tx, message)?,
            }
        }
        Ok(submitted)
    }
}

/// A deferred edit can have removed every turn. Its prompt is still prior work after the child
/// leaves the global queue (for example, while it is archived under D30).
pub fn has_native_edit(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM queued_messages WHERE thread_id = ?1 AND native_edit = 1)",
        [thread.as_bytes()],
        |row| row.get(0),
    )?)
}

pub fn native_stop(tx: &Transaction<'_>, turn: TurnId) -> Result<Option<bool>, DbError> {
    tx.query_row(
        "SELECT native_stop_by_agent FROM turns WHERE id = ?1",
        [turn.as_bytes()],
        |row| row.get(0),
    )
    .map_err(DbError::from)
}

/// What became of a native subagent's delegated task (L104, L105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeTask {
    /// The task opened the child's first turn.
    Submitted(Submitted),
    /// The child already has a turn, or is not a native subagent: nothing was opened.
    Taken,
    /// The running subagents fill a limit: the child waits for a slot.
    Full,
}

/// Whether an interactive prompt opened or joined a turn or is waiting for a subagent slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativePrompt {
    Submitted(Submitted),
    Deferred(trama_core::QueuedMessage),
}

/// Whether a queued interactive prompt could take a subagent slot.
#[derive(Debug)]
pub enum NativeResume {
    Started(Box<Turn>),
    Full,
    Taken,
}

/// The thread's last turn, if it has one.
pub fn last_turn_id(tx: &Transaction<'_>, thread: ThreadId) -> Result<Option<TurnId>, DbError> {
    tx.query_row(
        "SELECT id FROM turns WHERE thread_id = ?1 ORDER BY turn_index DESC LIMIT 1",
        [thread.as_bytes()],
        |row| row.get::<_, Vec<u8>>(0),
    )
    .optional()?
    .map(|id| TurnId::from_bytes(&id))
    .transpose()
    .map_err(DbError::from)
}

/// Tests whether the queued follow-up still follows the turn observed by this worker, or, with
/// no `previous`, the child still has no turn, as after an edit of its first prompt.
pub fn can_resume_subagent(
    tx: &Transaction<'_>,
    thread: ThreadId,
    (previous, owner): (Option<TurnId>, LeaseOwnerId),
    now: Timestamp,
) -> Result<bool, DbError> {
    Ok(
        crate::subagent_queue::can_admit(tx, thread, owner, now)? == Some(true)
            && open_turn_id(tx, thread)?.is_none()
            && last_turn_id(tx, thread)? == previous,
    )
}

/// The model of the turn the prompts waiting in a native child's queue open: the one their
/// entry asked for, or the model of the child's last turn.
pub fn resume_model(
    tx: &Transaction<'_>,
    thread: ThreadId,
    previous: Option<TurnId>,
) -> Result<Option<ModelRef>, DbError> {
    if let Some(model) = crate::subagent_queue::entry_model(tx, thread)? {
        return Ok(Some(model));
    }
    previous
        .map(|previous| Ok(load_turn(tx, previous)?.model))
        .transpose()
}

pub fn open_resumed_subagent(
    tx: &Transaction<'_>,
    thread: ThreadId,
    previous: Option<TurnId>,
    (expected, owner, now): (MutationVersion, LeaseOwnerId, Timestamp),
) -> Result<NativeResume, DbError> {
    ensure_accepts_prompt(tx, &load_thread(tx, thread)?)?;
    let model = resume_model(tx, thread, previous)?;
    let cited = crate::turn_environments::queued_environments(tx, thread)?;
    let crate::queue::QueueContents {
        contents,
        report,
        skills,
    } = take_queue(tx, thread)?;
    crate::subagent_queue::settle_in(tx, thread, !contents.is_empty())?;
    let Some(model) = model.filter(|_| !contents.is_empty()) else {
        return Ok(NativeResume::Taken);
    };
    claim_version(tx, thread, expected, now)?;
    let (turn, _) = open_turn_with(tx, thread, &model, &contents, now)?;
    crate::skill_invocations::record_invocations(tx, &turn, &skills, now)?;
    if report {
        expect_native_report(tx, turn.id)?;
    }
    carry_queued_native_stop(tx, thread, turn.id)?;
    crate::turn_environments::record_queued_in(tx, turn.id, cited.as_ref())?;
    write_lease(tx, turn.id, owner, after(now, UNCLAIMED_LEASE))?;
    Ok(NativeResume::Started(Box::new(turn)))
}

impl NativeTask {
    /// What the task submitted, when it opened the child's turn.
    pub fn submitted(self) -> Option<Submitted> {
        match self {
            Self::Submitted(submitted) => Some(submitted),
            Self::Taken | Self::Full => None,
        }
    }
}

/// Every turn of a native child waits for a slot (#189): the prompts its ended turn left wait in
/// the queue of the instance instead of opening the next turn. Returns whether the thread is a
/// native child.
pub fn queue_native_follow_up(
    tx: &Transaction<'_>,
    ended: &Turn,
    now: Timestamp,
) -> Result<bool, DbError> {
    let Some(parent) = crate::children::native_parent(tx, ended.thread_id)? else {
        return Ok(false);
    };
    if crate::queue::has_queue(tx, ended.thread_id)? {
        crate::subagent_queue::queue_resume_in(tx, (ended.thread_id, parent), ended.id, now)?;
    }
    Ok(true)
}

/// The parent of `thread` when a report must wait to wake it: `thread` is a native child with no
/// open turn, and the running children fill a limit or other children wait before it (L113).
pub fn report_deferral(
    tx: &Transaction<'_>,
    thread: ThreadId,
    limits: Option<(ThreadId, SubagentLimits)>,
    now: Timestamp,
) -> Result<Option<ThreadId>, DbError> {
    let Some((grandparent, limits)) = limits else {
        return Ok(None);
    };
    if open_turn_id(tx, thread)?.is_some() {
        return Ok(None);
    }
    let full = !crate::subagent_queue::slot_free(tx, grandparent, limits, now)?;
    Ok(full.then_some(grandparent))
}

/// Claims the report of the child's finished turn for `parent`; `false` when it was delivered.
pub fn claim_native_report(
    tx: &Transaction<'_>,
    parent: ThreadId,
    child_turn: TurnId,
) -> Result<bool, DbError> {
    Ok(tx.execute(
        "UPDATE turns SET native_report_pending = 0
         WHERE id = ?1 AND native_report_pending = 1 AND finished_at IS NOT NULL
           AND EXISTS (SELECT 1 FROM thread_children
                       WHERE thread_id = turns.thread_id AND parent_thread_id = ?2)",
        params![child_turn.as_bytes(), parent.as_bytes()],
    )? > 0)
}

/// Records that this native subagent turn owes a report to its parent.
pub fn expect_native_report(tx: &Transaction<'_>, turn: TurnId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_report_pending = 1 WHERE id = ?1",
        [turn.as_bytes()],
    )?;
    Ok(())
}

/// Makes the startup error available when the report is delivered after a restart.
pub fn mark_native_start_failed(tx: &Transaction<'_>, turn: TurnId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_start_failed = 1 WHERE id = ?1",
        [turn.as_bytes()],
    )?;
    Ok(())
}

pub fn expect_queued_report(tx: &Transaction<'_>, message: &QueuedMessage) -> Result<(), DbError> {
    tx.execute(
        "UPDATE queued_messages SET native_report_pending = 1 WHERE id = ?1",
        [message.id.as_bytes()],
    )?;
    Ok(())
}

impl Db {
    /// Requests cooperative cancellation of the open native turn or queued work.
    pub fn request_native_stop(
        &mut self,
        child: ThreadId,
        by_agent: bool,
    ) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let open = tx.execute(
                "UPDATE turns SET native_stop_by_agent = COALESCE(native_stop_by_agent, ?2),
                                  native_report_pending = 1
                 WHERE thread_id = ?1 AND finished_at IS NULL
                   AND EXISTS (SELECT 1 FROM thread_children
                               WHERE thread_id = ?1 AND profile IS NOT NULL)",
                params![child.as_bytes(), by_agent],
            )?;
            if open > 0 {
                return Ok(true);
            }
            Ok(tx.execute(
                "UPDATE thread_children
                 SET native_start_stop_by_agent = COALESCE(native_start_stop_by_agent, ?2)
                 WHERE thread_id = ?1 AND profile IS NOT NULL
                   AND (EXISTS (SELECT 1 FROM subagent_queue WHERE thread_id = ?1)
                        OR NOT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1))",
                params![child.as_bytes(), by_agent],
            )? > 0)
        })
    }

    /// Stop requests for children whose work is queued and ready to be ended.
    pub fn queued_native_stops(&self) -> Result<Vec<ThreadId>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT q.thread_id FROM subagent_queue q JOIN thread_children c
                 ON c.thread_id = q.thread_id
                 WHERE c.native_start_stop_by_agent IS NOT NULL AND q.isolating = 0",
            )?;
            statement
                .query_map([], |row| row.get::<_, Vec<u8>>(0))?
                .map(|thread| Ok(ThreadId::from_bytes(&thread?)?))
                .collect()
        })
    }

    /// Whether a parent agent, rather than a person, requested the stop of this turn.
    pub fn native_stop_by_agent(&self, turn: TurnId) -> Result<bool, DbError> {
        self.read(|tx| Ok(native_stop(tx, turn)?.unwrap_or(false)))
    }

    /// Whether a native subagent's turn failed before it could start.
    pub fn native_start_failed(&self, turn: TurnId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT native_start_failed FROM turns WHERE id = ?1",
                [turn.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// Submits an interactive prompt to a native child within the live limits (L104).
    pub fn submit_subagent_prompt(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        content: Vec<ContentBlock>,
        model: &ModelRef,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        (limits, sender): (SubagentLimits, Option<ThreadId>),
    ) -> Result<NativePrompt, DbError> {
        self.submit_subagent_prompt_with_drafts(
            (thread, parent),
            content,
            model,
            (expected, owner),
            (limits, sender),
            None,
        )
    }

    /// Submits the native child's prompt and consumes the drafts attached to it. A model the
    /// prompt asked for takes the child off the default model in the same write, when the prompt
    /// opens its turn (L189).
    pub fn submit_subagent_prompt_with_drafts(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        content: Vec<ContentBlock>,
        model: impl Into<crate::ModelChoice>,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        (limits, sender): (SubagentLimits, Option<ThreadId>),
        delivery: Option<&crate::PendingDelivery>,
    ) -> Result<NativePrompt, DbError> {
        let choice = model.into();
        let model = &choice.model;
        let content = self.redacted(content);
        let delivery = delivery.map(|delivery| self.redact_delivery(delivery));
        self.write(|tx, clock| {
            if let Some(delivery) = delivery {
                delivery.consume(tx)?;
            }
            let input = NativePromptWrite {
                thread,
                content,
                expected,
                report: sender == Some(parent),
                now: clock.now(),
            };
            if let Some(deferred) = input.defer(tx, parent, (limits, model), owner)? {
                return Ok(deferred);
            }
            let submitted = input.submit(tx, model, owner)?;
            if matches!(submitted, Submitted::Started { .. }) {
                choice.apply(tx, thread)?;
            }
            Ok(NativePrompt::Submitted(submitted))
        })
    }

    /// Reserves a slot and opens a turn from the child's prompts in a single write.
    pub fn resume_queued_subagent(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        previous: Option<TurnId>,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        limits: SubagentLimits,
    ) -> Result<NativeResume, DbError> {
        self.resume_queued_subagent_in_order(
            (thread, parent),
            previous,
            (expected, owner),
            (limits, None),
        )
    }

    /// Opens a follow-up only if the scheduler's view of priority still holds.
    pub fn resume_queued_subagent_in_order(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        previous: Option<TurnId>,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        (limits, priority): (SubagentLimits, Option<QueuePriority>),
    ) -> Result<NativeResume, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            if !can_resume_subagent(tx, thread, (previous, owner), now)? {
                return Ok(NativeResume::Taken);
            }
            if !can_take_slot(tx, parent, now, limits, priority)? {
                return Ok(NativeResume::Full);
            }
            open_resumed_subagent(tx, thread, previous, (expected, owner, now))
        })
    }

    /// Delivers the report of a finished task exactly once. Without a model and owner, it
    /// stays queued for the parent's next turn even when the parent cannot be woken now.
    pub fn submit_native_report(
        &mut self,
        (parent, child_turn): (ThreadId, TurnId),
        content: Vec<ContentBlock>,
        wake: Option<(&ModelRef, LeaseOwnerId)>,
        expected: MutationVersion,
    ) -> Result<Option<Submitted>, DbError> {
        self.submit_native_report_in_limits((parent, child_turn), content, wake, expected, None)
            .map(|report| report.map(|(submitted, _)| submitted))
    }

    /// Delivers a report, deferring a wake when its parent is a subagent without a slot.
    pub fn submit_native_report_in_limits(
        &mut self,
        (parent, child_turn): (ThreadId, TurnId),
        content: Vec<ContentBlock>,
        wake: Option<(&ModelRef, LeaseOwnerId)>,
        expected: MutationVersion,
        limits: Option<(ThreadId, SubagentLimits)>,
    ) -> Result<Option<(Submitted, bool)>, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            if !claim_native_report(tx, parent, child_turn)? {
                return Ok(None);
            }
            let now = clock.now();
            let deferred = report_deferral(tx, parent, limits, now)?;
            let claim = wake.map(|(_, owner)| (owner, after(now, UNCLAIMED_LEASE)));
            let submitted = if let Some((model, owner)) = wake.filter(|_| deferred.is_none()) {
                submit_in(tx, parent, content, model, expected, Some(owner), now)?
            } else {
                claim_version(tx, parent, expected, now)?;
                Submitted::Queued(enqueue(tx, parent, &content, now)?)
            };
            if let Some(grandparent) = deferred {
                crate::subagent_queue::queue_in(tx, (parent, grandparent), None, claim, now)?;
            }
            Ok(Some((submitted, deferred.is_some())))
        })
    }

    /// Opens the delegated turn and marks its report as pending in the same transaction, when
    /// the native subagents running in the instance leave the child a slot within `limits`
    /// (L104): the count and the turn it opens are one write, so two processes cannot both take
    /// the last slot.
    pub fn submit_native_task(
        &mut self,
        child: ThreadId,
        content: Vec<ContentBlock>,
        model: &ModelRef,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        limits: SubagentLimits,
    ) -> Result<NativeTask, DbError> {
        self.submit_native_task_in_order(child, content, model, (expected, owner), (limits, None))
    }

    /// Opens a delegated task only if the scheduler's view of priority still holds.
    pub fn submit_native_task_in_order(
        &mut self,
        child: ThreadId,
        content: Vec<ContentBlock>,
        model: &ModelRef,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        (limits, priority): (SubagentLimits, Option<QueuePriority>),
    ) -> Result<NativeTask, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let Some(parent) = crate::children::native_parent(tx, child)? else {
                return Ok(NativeTask::Taken);
            };
            if has_turns(tx, child)? {
                return Ok(NativeTask::Taken);
            }
            let now = clock.now();
            if crate::subagent_queue::can_admit(tx, child, owner, now)? == Some(false)
                || !can_take_slot(tx, parent, now, limits, priority)?
            {
                return Ok(NativeTask::Full);
            }
            crate::subagent_queue::take_in(tx, child)?;
            open_native_task(tx, child, content, model, (expected, owner, now))
                .map(NativeTask::Submitted)
        })
    }

    /// Records an unstarted subagent's failure without opening a live slot for it.
    pub fn fail_native_start(
        &mut self,
        child: ThreadId,
        model: &ModelRef,
        reason: &str,
        (report_pending, owner): (bool, LeaseOwnerId),
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        let failed = TurnState::Failed {
            category: trama_core::FailureCategory::Internal,
            message: self.redacted_text(reason),
            resume_at: None,
        };
        self.end_native_start(
            child,
            model,
            &failed,
            (report_pending, Some(owner)),
            expected,
        )
    }

    /// Ends stopped work without taking a slot. A stopped follow-up keeps its prompts in the
    /// transcript, and the parent receives one report for the cancelled turn.
    pub fn stop_queued_native_work(
        &mut self,
        child: ThreadId,
        owner: LeaseOwnerId,
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let first_task = queued_stop(tx, child)?;
            let Some(first_task) = first_task else {
                return Ok(None);
            };
            if open_turn_id(tx, child)?.is_some()
                || crate::subagent_queue::can_admit(tx, child, owner, now)? != Some(true)
            {
                return Ok(None);
            }
            let Some(model) = resume_model(tx, child, last_turn_id(tx, child)?)? else {
                return Ok(None);
            };
            claim_version(tx, child, expected, now)?;
            let prompts = if first_task {
                Vec::new()
            } else {
                take_queue(tx, child)?.contents
            };
            let (turn, _) = open_turn_with(tx, child, &model, &prompts, now)?;
            record_unstarted_native_outcome(tx, &turn, &TurnState::Cancelled, now)?;
            crate::subagent_queue::drop_in(tx, child)?;
            expect_native_report(tx, turn.id)?;
            Ok(Some(turn.id))
        })
    }

    /// Records a final turn for a subagent that did not start.
    fn end_native_start(
        &mut self,
        child: ThreadId,
        model: &ModelRef,
        state: &TurnState,
        (report_pending, owner): (bool, Option<LeaseOwnerId>),
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        self.write(|tx, clock| {
            if has_turns(tx, child)? {
                return Ok(None);
            }
            let now = clock.now();
            if let Some(owner) = owner
                && crate::subagent_queue::can_admit(tx, child, owner, now)? == Some(false)
            {
                return Ok(None);
            }
            claim_version(tx, child, expected, now)?;
            let (turn, _) = open_turn_with(tx, child, model, &[], now)?;
            record_unstarted_native_outcome(tx, &turn, state, now)?;
            crate::subagent_queue::drop_in(tx, child)?;
            if report_pending {
                expect_native_report(tx, turn.id)?;
            }
            Ok(Some(turn.id))
        })
    }
}

fn can_take_slot(
    tx: &Transaction<'_>,
    parent: ThreadId,
    now: Timestamp,
    limits: SubagentLimits,
    priority: Option<QueuePriority>,
) -> Result<bool, DbError> {
    if let Some(expected) = priority
        && crate::subagent_queue::priority(tx)? != expected
    {
        return Ok(false);
    }
    Ok(crate::children::running_subagents(tx, now)?.admits(parent, limits))
}

/// For a queued stop this worker can process, whether it stops the initial task.
fn queued_stop(tx: &Transaction<'_>, child: ThreadId) -> Result<Option<bool>, DbError> {
    Ok(tx
        .query_row(
            "SELECT q.task IS NOT NULL FROM subagent_queue q JOIN thread_children c
         ON c.thread_id = q.thread_id WHERE q.thread_id = ?1
         AND q.isolating = 0 AND c.native_start_stop_by_agent IS NOT NULL",
            [child.as_bytes()],
            |row| row.get(0),
        )
        .optional()?)
}
