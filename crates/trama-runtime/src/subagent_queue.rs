//! The concurrency limits of the native subagents (#186, L104), as the reference's
//! `SubagentExecutionCoordinator`, with one queue for the whole instance (#189, L113).
//!
//! `subagents.max_per_thread` and `subagents.max_total` count the children whose turn runs, not
//! the ones that exist. The total counts in the whole instance, by the live turns of the database
//! as the warning of the other threads does, and not by process as the reference does: the app
//! and each `trama run` share the slots. A limit of 0 pauses new subagent work, and the spawn is
//! refused with the reference's text.
//!
//! Over a limit, the child is not refused: it waits, as "Queued", in the queue of the database
//! (`trama_db::QueuedSubagent`), with its first task or, once it ran, for the prompts of its own
//! queue: every turn of a child waits for a slot, not only the first. Every process admits from
//! that queue, in its order: a slot goes to the oldest child of the first parent that fits its
//! limit, and that parent goes to the back (`rotate_left`), so the slots rotate between the parents
//! of every process. A process starts the children it queued, which it claims while it lives, and
//! the ones nobody claims any more, as those of a process that went down; it stops at a child that
//! another live process claims, which that process starts. The child's turn opens only in the same
//! write that counts the running ones and takes the child out of the queue, so two processes
//! cannot both take the last slot, nor start the same child.
//!
//! A runtime admits while children it queued wait: when a turn of it ends, when a spawn joins the
//! queue and, as a turn of another process ending or a changed setting reaches no event here, a
//! moment apart: a change of the setting takes effect at once. With
//! [`crate::Options::with_subagent_recovery`], it also watches the instance for as long as it
//! lives: it admits the children a process that went down left queued, closes the turns of
//! children that process left open (H10) and delivers the reports it left pending.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use trama_core::{ModelRef, ThreadId, TurnId};
use trama_db::{QueuePriority, QueuedSubagent, QueuedTask, SubagentLimits};

use crate::owner::Prepared;
use crate::runtime::PreparedPrompt;
use crate::{InstanceEvent, Runtime, RuntimeError, Settings, SettingsError};

/// The setting of how many subagents of one parent may run at once.
pub const MAX_PER_THREAD_SETTING: &str = "subagents.max_per_thread";

/// The setting of how many subagents may run at once in the instance.
pub const MAX_TOTAL_SETTING: &str = "subagents.max_total";

/// The refusal of a spawn while a limit is 0, the reference's text.
pub const SPAWNING_PAUSED: &str = "subagent spawning is paused by the concurrency settings";

const DEFAULT_PER_THREAD: u32 = 4;
const DEFAULT_TOTAL: u32 = 8;

/// How long the queue waits before it reads the database again, for what no event tells this
/// runtime: a turn of another process that ended, or a setting that changed.
pub const RECHECK: Duration = Duration::from_millis(250);

/// The limits of the settings; a value of the wrong type is refused with its key.
fn per_thread(settings: &Settings) -> Result<u32, SettingsError> {
    Ok(settings
        .get(MAX_PER_THREAD_SETTING)?
        .unwrap_or(DEFAULT_PER_THREAD))
}

fn total(settings: &Settings) -> Result<u32, SettingsError> {
    Ok(settings.get(MAX_TOTAL_SETTING)?.unwrap_or(DEFAULT_TOTAL))
}

/// Refuses a spawn while a limit is 0, or while the limits do not hold, with why.
pub fn refuse_paused(limits: SubagentLimits) -> Result<(), RuntimeError> {
    if limits.paused() {
        return Err(RuntimeError::SubagentRefused {
            reason: SPAWNING_PAUSED.to_owned(),
        });
    }
    Ok(())
}

impl crate::runtime::Inner {
    fn subagent_total(&self) -> Result<u32, RuntimeError> {
        Ok(total(&self.live_settings(None)?)?)
    }

    pub(crate) fn subagent_limits(
        &self,
        root: Option<&std::path::Path>,
    ) -> Result<SubagentLimits, RuntimeError> {
        Ok(SubagentLimits {
            per_thread: per_thread(&self.live_settings(root)?)?,
            total: self.subagent_total()?,
        })
    }
}

/// Which native subagents a runtime watches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Watch {
    /// The children it queued, while they wait.
    Own,
    /// The children it queued and, of what a process that went down left, only the descendants
    /// of the threads it was told of, as a `trama run` (L121).
    Descendants,
    /// Every child of the instance, for as long as the runtime lives: it also recovers what a
    /// process that went down left, as the app.
    Instance,
}

/// The children whose orphaned work a runtime may take over.
enum Orphans {
    All,
    Of(HashSet<ThreadId>),
}

impl Orphans {
    fn contains(&self, thread: ThreadId) -> bool {
        match self {
            Self::All => true,
            Self::Of(threads) => threads.contains(&thread),
        }
    }
}

/// The first task of a child, ready to send.
#[derive(Debug)]
pub enum DelegatedTask {
    New {
        prompt: String,
        model: Box<(ModelRef, Prepared)>,
    },
    Prepared(Box<PreparedPrompt>),
}

/// What this runtime keeps of the queue of the database: the first tasks of the children it
/// queued, already prepared, and whether a task admits as slots open.
#[derive(Debug, Default)]
pub struct Queue {
    tasks: Mutex<HashMap<ThreadId, DelegatedTask>>,
    /// One admission at a time in this runtime.
    admitting: tokio::sync::Mutex<()>,
    /// Whether a task admits the queue as slots open.
    driving: Arc<AtomicBool>,
    /// The threads whose descendants a runtime that recovers only descendants takes over.
    roots: Mutex<HashSet<ThreadId>>,
}

impl Queue {
    fn tasks(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, DelegatedTask>> {
        self.tasks.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn keep(&self, child: ThreadId, task: DelegatedTask) {
        self.tasks().insert(child, task);
    }

    fn take(&self, child: ThreadId) -> Option<DelegatedTask> {
        self.tasks().remove(&child)
    }
}

/// The child the next slot goes to, of the children `queued` in the order of the rotation: the
/// oldest child of the first parent that `fits` its limit.
fn next_admitted<T>(
    queued: &[T],
    parent_of: impl Fn(&T) -> ThreadId,
    mut fits: impl FnMut(ThreadId) -> bool,
) -> Option<&T> {
    let mut seen = HashSet::new();
    queued
        .iter()
        .filter(|waiting| seen.insert(parent_of(waiting)))
        .find(|waiting| fits(parent_of(waiting)))
}

/// How the start of a child that left the queue went.
enum Start {
    Started,
    Full,
}

/// Why a child that left the queue did not start, and the turn the start opened, if it did.
struct NotStarted {
    reason: String,
    opened: Option<TurnId>,
}

impl NotStarted {
    fn before_turn(reason: impl Into<String>) -> Self {
        Self {
            reason: reason.into(),
            opened: None,
        }
    }
}

impl Runtime {
    /// Applies stop requests even when all slots are occupied. The admission lock is held.
    async fn stop_queued_subagents(&self) -> Result<(), RuntimeError> {
        let (stops, queued) = self
            .inner
            .db
            .run(|db| Ok((db.queued_native_stops()?, db.subagent_queue()?)))
            .await?;
        if stops.is_empty() {
            return Ok(());
        }
        let stops: HashSet<_> = stops.into_iter().collect();
        let orphans = self.orphans().await;
        let owner = self.inner.owner;
        for waiting in queued.iter().filter(|waiting| {
            stops.contains(&waiting.child)
                && (waiting.owner == Some(owner)
                    || waiting.owner.is_none() && orphans.contains(waiting.child))
        }) {
            let child = waiting.child;
            let turn = self
                .inner
                .db
                .write(child, move |db, version| {
                    db.stop_queued_native_work(child, owner, version)
                })
                .await?;
            if let Some(turn) = turn {
                self.inner.subagent_queue.take(child);
                self.inner
                    .events
                    .send(InstanceEvent::ThreadChanged { thread: child });
                self.deliver_finished_subagent(turn).await;
                self.inner.native_started.finish(child);
            }
        }
        Ok(())
    }

    /// Queues the child's first task, claimed by this runtime, and admits the queue: `Ok(true)`
    /// when the child started now, `Ok(false)` when it waits for a slot, or why its turn could
    /// not start.
    pub(crate) async fn enqueue_subagent(
        &self,
        child: ThreadId,
        prompt: String,
        model: (ModelRef, Prepared),
    ) -> Result<bool, String> {
        let queue = &self.inner.subagent_queue;
        let outcome = {
            let _one = queue.admitting.lock().await;
            let (owner, ttl) = (self.inner.owner, self.inner.lease.ttl);
            let (text, chosen) = (prompt.clone(), model.0.clone());
            self.inner
                .db
                .run(move |db| db.queue_native_task(child, &text, &chosen, (owner, ttl)))
                .await
                .map_err(|error| error.to_string())?;
            queue.keep(
                child,
                DelegatedTask::New {
                    prompt,
                    model: Box::new(model),
                },
            );
            self.admit_locked(Some(child)).await
        };
        self.drive_subagents();
        outcome.unwrap_or(Ok(false))
    }

    /// Starts the waiting children while the limits leave slots.
    async fn admit_subagents(&self) {
        let _one = self.inner.subagent_queue.admitting.lock().await;
        self.admit_locked(None).await;
    }

    /// The admission, with this runtime's turn to admit held: returns how the start of
    /// `spawning` went, if it left the queue. A child from the queue that cannot start ends
    /// with a failed turn, and its parent gets the failure as its report.
    async fn admit_locked(&self, spawning: Option<ThreadId>) -> Option<Result<bool, String>> {
        let mut spawned = None;
        if let Err(error) = self.stop_queued_subagents().await {
            tracing::warn!(%error, "queued subthread stops could not be processed");
        }
        let total = self.inner.subagent_total().unwrap_or(0);
        let mut tried = HashSet::new();
        loop {
            let read = self.inner.db.run(|db| db.subagent_admission()).await;
            let (running, queued, priority) = match read {
                Ok(read) => read,
                Err(error) => {
                    tracing::warn!(%error, "the subagent queue could not be read");
                    return spawned;
                }
            };
            // A task another process started or stopped is no longer this runtime's to keep.
            self.inner
                .subagent_queue
                .tasks()
                .retain(|child, _| queued.iter().any(|waiting| waiting.child == *child));
            if running.total() >= total {
                return spawned;
            }
            // A child nobody claims any more is this runtime's only within its watch (L121).
            let orphans = self.orphans().await;
            let queued: Vec<QueuedSubagent> = queued
                .into_iter()
                .filter(|waiting| waiting.owner.is_some() || orphans.contains(waiting.child))
                .filter(|waiting| !waiting.isolating)
                .collect();
            let limits = self.per_thread_limits(&queued).await;
            let Some(next) = next_admitted(
                &queued,
                |waiting| waiting.parent,
                |parent| running.of(parent) < limits.get(&parent).copied().unwrap_or(0),
            ) else {
                return spawned;
            };
            // Another live process starts the children it queued; a child tried already in
            // this admission and still queued waits for the next one.
            if !next.admissible_by(self.inner.owner) || !tried.insert(next.child) {
                return spawned;
            }
            let next = next.clone();
            let outcome = match self.start_queued(&next, priority).await {
                Ok(Start::Started) => Ok(true),
                Ok(Start::Full) => return spawned,
                Err(not_started) => {
                    let reason = not_started.reason.clone();
                    self.not_started(&next, not_started, Some(next.child) == spawning)
                        .await;
                    Err(reason)
                }
            };
            if Some(next.child) == spawning {
                spawned = Some(outcome);
            }
        }
    }

    /// The per-thread limit of each parent in the queue, from the settings of its workspace.
    async fn per_thread_limits(&self, queued: &[QueuedSubagent]) -> HashMap<ThreadId, u32> {
        let parents: Vec<ThreadId> = queued
            .iter()
            .map(|waiting| waiting.parent)
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let roots = self
            .inner
            .db
            .run(move |db| {
                let threads = db.threads_by_id(&parents)?;
                let workspaces = threads
                    .values()
                    .map(|thread| thread.workspace_id)
                    .collect::<HashSet<_>>()
                    .into_iter()
                    .collect::<Vec<_>>();
                let roots = db.workspace_roots(&workspaces)?;
                Ok((threads, roots))
            })
            .await
            .unwrap_or_default();
        let (threads, roots) = roots;
        let limits: HashMap<_, _> = roots
            .iter()
            .map(|(workspace, root)| {
                let limit = self
                    .inner
                    .live_settings(root.as_deref())
                    .ok()
                    .and_then(|settings| per_thread(&settings).ok())
                    .unwrap_or(0);
                (*workspace, limit)
            })
            .collect();
        threads
            .into_iter()
            .map(|(parent, thread)| {
                (
                    parent,
                    limits.get(&thread.workspace_id).copied().unwrap_or(0),
                )
            })
            .collect()
    }

    /// Admits the queue in the background while children this runtime claims wait or, with the
    /// recovery of the instance, for as long as the runtime lives: when a turn of this runtime
    /// ends, and a moment apart for what only the database shows.
    pub(crate) fn drive_subagents(&self) {
        let queue = &self.inner.subagent_queue;
        if queue.driving.swap(true, Ordering::AcqRel) {
            return;
        }
        let driving = Arc::clone(&queue.driving);
        let weak = self.downgrade();
        let mut events = self.inner.events.subscribe();
        tokio::spawn(async move {
            let mut recheck = tokio::time::interval(RECHECK);
            recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            let mut tending = Tending::default();
            loop {
                tokio::select! {
                    heard = events.recv() => {
                        if matches!(heard, Err(tokio::sync::broadcast::error::RecvError::Closed)) {
                            driving.store(false, Ordering::Release);
                            return;
                        }
                        if !matches!(
                            heard,
                            Ok(InstanceEvent::TurnEnded { .. })
                                | Err(tokio::sync::broadcast::error::RecvError::Lagged(_))
                        ) {
                            continue;
                        }
                    }
                    _ = recheck.tick() => {}
                }
                let Some(runtime) = weak.upgrade() else {
                    driving.store(false, Ordering::Release);
                    return;
                };
                if runtime.tend_subagents(&mut tending).await {
                    continue;
                }
                driving.store(false, Ordering::Release);
                // A child queued after the check found the task still driving.
                if !runtime.claims_subagents().await || driving.swap(true, Ordering::AcqRel) {
                    return;
                }
            }
        });
    }

    /// One round of the background admission: renews the claim on the children this runtime
    /// queued, recovers what a process that went down left and admits. Returns whether to go on.
    async fn tend_subagents(&self, tending: &mut Tending) -> bool {
        let (owner, timing) = (self.inner.owner, self.inner.lease);
        let queued = self
            .inner
            .db
            .run(|db| db.subagent_queue())
            .await
            .unwrap_or_default();
        let claims = queued.iter().any(|waiting| waiting.owner == Some(owner));
        if claims && tending.due(Tick::Renew, timing.renew_every) {
            let renewed = self
                .inner
                .db
                .run(move |db| db.renew_subagent_claims(owner, timing.ttl))
                .await;
            if let Err(error) = renewed {
                tracing::warn!(%error, "the claim on the queued subthreads was not renewed");
            }
        }
        let recovery = self.inner.subagent_watch != Watch::Own;
        if recovery && tending.due(Tick::Recover, timing.renew_every) {
            self.recover_and_admit().await;
        } else if !queued.is_empty() {
            self.admit_subagents().await;
        }
        recovery || self.claims_subagents().await
    }

    /// Gives this runtime a chance to pick up recoverable work before the CLI decides to exit.
    pub(crate) async fn recover_before_waiting(&self) {
        if self.inner.subagent_watch != Watch::Own {
            self.recover_and_admit().await;
        }
    }

    /// Takes over the native subagents that descend from `thread` and that a process that went
    /// down left, in a runtime that recovers only descendants (L121), as the thread of a
    /// `trama run`; the app's runtime takes over every one already.
    pub fn recover_subagents_of(&self, thread: ThreadId) {
        self.inner
            .subagent_queue
            .roots
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread);
        self.drive_subagents();
    }

    /// The children whose orphaned work this runtime may take over now.
    async fn orphans(&self) -> Orphans {
        let roots: Vec<ThreadId> = match self.inner.subagent_watch {
            Watch::Instance => return Orphans::All,
            Watch::Own => return Orphans::Of(HashSet::new()),
            Watch::Descendants => self
                .inner
                .subagent_queue
                .roots
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .copied()
                .collect(),
        };
        if roots.is_empty() {
            return Orphans::Of(HashSet::new());
        }
        match self.inner.db.run(move |db| db.descendants(&roots)).await {
            Ok(threads) => Orphans::Of(threads),
            Err(error) => {
                tracing::warn!(%error, "the descendants of the run's threads were not read");
                Orphans::Of(HashSet::new())
            }
        }
    }

    async fn recover_and_admit(&self) {
        let _one = self.inner.subagent_queue.admitting.lock().await;
        self.recover_subagents().await;
        if self.inner.subagent_watch == Watch::Descendants
            && let Orphans::Of(children) = self.orphans().await
            && !children.is_empty()
        {
            let lease = (self.inner.owner, self.inner.lease.ttl);
            if let Err(error) = self
                .inner
                .db
                .run(move |db| db.claim_unowned_queued_subagents(&children, lease))
                .await
            {
                tracing::warn!(%error, "the orphaned subthreads were not claimed");
            }
        }
        self.admit_locked(None).await;
    }

    /// Whether children this runtime claims wait in the queue.
    async fn claims_subagents(&self) -> bool {
        let owner = self.inner.owner;
        self.inner
            .db
            .run(move |db| db.claimed_subagent_work_pending(owner))
            .await
            .unwrap_or(false)
    }

    /// Ends as failed the children whose copy a process that went down was making (L120), closes
    /// the turns of children whose process went down (H10), whose prompts left wait for a slot,
    /// and delivers the reports such a process left pending, once each.
    async fn recover_subagents(&self) {
        let grace = self.inner.lease.ttl;
        let found = self
            .inner
            .db
            .run(move |db| {
                Ok((
                    db.abandoned_isolations()?,
                    db.expired_native_turns()?,
                    db.undelivered_native_reports(grace)?,
                ))
            })
            .await;
        let (abandoned, expired, undelivered) = match found {
            Ok(found) => found,
            Err(error) => {
                tracing::warn!(%error, "the subthreads left by another process could not be read");
                return;
            }
        };
        let orphans = self.orphans().await;
        // A half-made copy is not made again: the child ends failed, and its parent hears why.
        for (child, model) in abandoned
            .into_iter()
            .filter(|(child, _)| orphans.contains(*child))
        {
            let reason = crate::subagents::ISOLATION_INTERRUPTED;
            if let Some(turn) = self.record_start_failure(child, model, reason, true).await {
                self.deliver_finished_subagent(turn).await;
            }
        }
        for thread in expired
            .into_iter()
            .filter(|thread| orphans.contains(*thread))
        {
            match self.close_expired_turn(thread).await {
                Ok(Some(closed)) => crate::subagents::turn_ended(self, &closed).await,
                Ok(None) => {}
                Err(error) => tracing::warn!(%thread, %error, "the expired subthread turn stayed"),
            }
        }
        for (turn, _) in undelivered
            .into_iter()
            .filter(|(_, child)| orphans.contains(*child))
        {
            self.deliver_finished_subagent(turn).await;
        }
    }

    pub(crate) async fn deliver_finished_subagent(&self, turn: TurnId) {
        match self.inner.db.run(move |db| db.turn(turn)).await {
            Ok(turn) => crate::subagents::turn_ended(self, &turn).await,
            Err(error) => tracing::warn!(%turn, %error, "the pending report was not read"),
        }
    }

    /// Delivers, in the background, the report a native child's turn that lost its reservation
    /// owes its parent, and admits the prompts the turn left (#189, H10).
    pub(crate) fn report_recovered(&self, turn: trama_core::Turn) {
        let runtime = self.clone();
        // The delivery wakes the parent, whose prompt can recover a turn again: the future is
        // boxed to end the cycle of types.
        let task: std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> =
            Box::pin(async move {
                crate::subagents::turn_ended(&runtime, &turn).await;
                runtime.drive_subagents();
            });
        tokio::spawn(task);
    }

    /// Starts the child that left the queue: its first task or the prompts of its own queue.
    async fn start_queued(
        &self,
        next: &QueuedSubagent,
        priority: QueuePriority,
    ) -> Result<Start, NotStarted> {
        let (child, parent) = (next.child, next.parent);
        if next.owner.is_none() && !self.claim_orphan(child, next.previous).await {
            return Ok(Start::Full);
        }
        let Some(task) = &next.task else {
            self.inner.native_started.add_resume(child);
            return self
                .resume_subagent(child, parent, next.previous, priority)
                .await;
        };
        let delegated = if let Some(delegated) = self.inner.subagent_queue.take(child) {
            delegated
        } else {
            // A child another process queued and left: this runtime follows it now.
            self.inner.native_started.add(parent, child);
            self.adopted_task(child, task)
                .await
                .map_err(NotStarted::before_turn)?
        };
        let (started, task) = self.start_waiting(child, delegated, priority).await;
        if let Some(task) = task {
            self.inner.subagent_queue.keep(child, task);
        }
        started
    }

    async fn claim_orphan(&self, child: ThreadId, previous: Option<TurnId>) -> bool {
        let lease = (self.inner.owner, self.inner.lease.ttl);
        match self
            .inner
            .db
            .run(move |db| db.claim_queued_subagent(child, previous, lease))
            .await
        {
            Ok(claimed) => claimed,
            Err(error) => {
                tracing::warn!(%child, %error, "the orphaned subthread was not claimed");
                false
            }
        }
    }

    /// The first task of a child queued by another process, with its model prepared here.
    async fn adopted_task(
        &self,
        child: ThreadId,
        task: &QueuedTask,
    ) -> Result<DelegatedTask, String> {
        let model = self
            .prepare_model(child, task.model.clone())
            .await
            .map_err(|error| error.to_string())?;
        Ok(DelegatedTask::New {
            prompt: task.prompt.clone(),
            model: Box::new(model),
        })
    }

    /// Sends the child its task, in a turn this runtime runs, and records that the parent waits
    /// for its report. The turn is kept for a view to follow, as a woken turn. Without a slot
    /// after all, the task comes back, prepared, to wait again.
    async fn start_waiting(
        &self,
        child: ThreadId,
        task: DelegatedTask,
        priority: QueuePriority,
    ) -> (Result<Start, NotStarted>, Option<DelegatedTask>) {
        let prepared = match task {
            DelegatedTask::New { prompt, model } => {
                match self
                    .prepare_existing(child, crate::Prompt::text(prompt), Some(*model))
                    .await
                {
                    Ok(prepared) => prepared,
                    Err(error) => return (Err(NotStarted::before_turn(error.to_string())), None),
                }
            }
            DelegatedTask::Prepared(prompt) => *prompt,
        };
        let submitted = match self.submit_prepared(&prepared, Some(priority)).await {
            Ok(submitted) => submitted,
            Err(RuntimeError::SubagentTaskTaken) => return (Ok(Start::Started), None),
            Err(RuntimeError::SubagentSlotsFull) => {
                return (
                    Ok(Start::Full),
                    Some(DelegatedTask::Prepared(Box::new(prepared))),
                );
            }
            Err(error) => return (Err(NotStarted::before_turn(error.to_string())), None),
        };
        let opened = match &submitted {
            trama_db::Submitted::Started { turn, .. } => Some(turn.id),
            trama_db::Submitted::Queued(_) => None,
        };
        let started = match self.finish_prepared(prepared, submitted).await {
            Ok(crate::Sent::Started(handle)) => {
                self.inner.woken.start(child, || handle);
                Ok(Start::Started)
            }
            Ok(crate::Sent::Queued(_)) => Ok(Start::Started),
            Err(error) => Err(NotStarted {
                reason: error.to_string(),
                opened,
            }),
        };
        (started, None)
    }

    async fn resume_subagent(
        &self,
        child: ThreadId,
        parent: ThreadId,
        previous: Option<TurnId>,
        priority: QueuePriority,
    ) -> Result<Start, NotStarted> {
        match self
            .resume_subagent_turn(child, parent, previous, priority)
            .await
        {
            Ok(Some(handle)) => {
                self.inner.woken.start(child, || handle);
                Ok(Start::Started)
            }
            Ok(None) => {
                self.inner.native_started.finish_resume(child);
                Ok(Start::Started)
            }
            Err((RuntimeError::SubagentSlotsFull, _)) => {
                self.inner.native_started.finish_resume(child);
                Ok(Start::Full)
            }
            Err((error, opened)) => {
                self.inner.native_started.finish_resume(child);
                Err(NotStarted {
                    reason: error.to_string(),
                    opened,
                })
            }
        }
    }

    /// Ends a child from the queue that did not start: the turn the start opened, or the child
    /// with no turn yet, or the prompts of its queue, end failed with why, and its parent gets
    /// the failure as its report (L105), unless the spawn of the child tells the parent itself.
    /// The child leaves the queue either way.
    async fn not_started(&self, next: &QueuedSubagent, not_started: NotStarted, spawning: bool) {
        let child = next.child;
        let owner = self.inner.owner;
        let NotStarted { reason, opened } = not_started;
        self.inner.subagent_queue.take(child);
        let previous = next.previous;
        let failed = match (opened, &next.task) {
            (Some(turn), _) => {
                let message = reason.clone();
                self.inner
                    .db
                    .run(move |db| db.fail_opened_native_turn(turn, &message, !spawning))
                    .await
            }
            (None, None) => {
                let message = reason.clone();
                self.inner
                    .db
                    .run(move |db| {
                        db.fail_queued_native_prompts(child, (previous, owner), &message)
                    })
                    .await
            }
            (None, Some(task)) if !spawning => Ok(self
                .record_start_failure(child, task.model.clone(), &reason, true)
                .await),
            (None, Some(_)) => Ok(None),
        };
        match failed {
            Ok(Some(turn)) => {
                if opened.is_some() || next.task.is_none() {
                    self.inner
                        .events
                        .send(InstanceEvent::ThreadChanged { thread: child });
                }
                self.deliver_finished_subagent(turn).await;
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%child, %error, "the failed start was not recorded"),
        }
        if !spawning {
            self.inner.native_started.finish(child);
        }
    }
}

/// What the background admission does now and then, rather than at every round.
#[derive(Debug, Default)]
struct Tending {
    renewed: Option<std::time::Instant>,
    recovered_at: Option<std::time::Instant>,
}

#[derive(Debug, Clone, Copy)]
enum Tick {
    Renew,
    Recover,
}

impl Tending {
    /// Whether `every` passed since the last time of `tick`, which then happens now.
    fn due(&mut self, tick: Tick, every: Duration) -> bool {
        let last = match tick {
            Tick::Renew => &mut self.renewed,
            Tick::Recover => &mut self.recovered_at,
        };
        let now = std::time::Instant::now();
        if last.is_some_and(|last| now.duration_since(last) < every) {
            return false;
        }
        *last = Some(now);
        true
    }
}

#[cfg(test)]
#[path = "subagent_queue_tests.rs"]
mod tests;
