//! The concurrency limits of the native subagents (#186, L104), as the reference's
//! `SubagentExecutionCoordinator`.
//!
//! `subagents.max_per_thread` and `subagents.max_total` count the children whose turn runs, not
//! the ones that exist. The total counts in the whole instance, by the live turns of the database
//! as the warning of the other threads does, and not by process as the reference does: the app
//! and each `trama run` share the slots. A limit of 0 pauses new subagent work, and the spawn is
//! refused with the reference's text.
//!
//! Over a limit, the child is not refused: it waits in this runtime's queue, which shows as
//! "Queued", since it has no turn yet. The queue keeps the parents in the order they first
//! waited, each with its children; a slot goes to the first parent whose oldest child fits, and
//! the parents after it come first next time (`rotate_left`), so the slots rotate between the
//! parents. The child's first turn opens only in the same write that counts the running ones, so
//! two processes cannot both take the last slot.
//!
//! The queue admits again when a turn of this runtime ends, when a spawn joins it and, as a turn
//! of another process ending or a changed setting reaches no event here, a moment apart while
//! anything waits: a change of the setting takes effect at once.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use trama_core::{ContentBlock, ModelRef, ThreadId};
use trama_db::SubagentLimits;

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

/// A child waiting for a slot, with what its first turn needs.
#[derive(Debug)]
pub struct Waiting {
    pub child: ThreadId,
    pub parent: ThreadId,
    pub task: Option<DelegatedTask>,
    /// The root of the parent's workspace, whose settings hold the limits.
    pub root: Option<PathBuf>,
}

#[derive(Debug)]
pub enum DelegatedTask {
    New {
        prompt: String,
        model: Box<(ModelRef, Prepared)>,
    },
    Prepared(Box<PreparedPrompt>),
}

/// The children of this runtime waiting for a slot.
#[derive(Debug, Default)]
pub struct Queue {
    state: Mutex<State>,
    /// One admission at a time in this runtime.
    admitting: tokio::sync::Mutex<()>,
    /// Whether a task admits the queue as slots open.
    driving: Arc<AtomicBool>,
}

#[derive(Debug, Default)]
struct State {
    /// The parents with children waiting, in the order the slots go to them.
    parents: VecDeque<ThreadId>,
    waiting: HashMap<ThreadId, VecDeque<Waiting>>,
}

impl Queue {
    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn push(&self, waiting: Waiting) {
        let mut state = self.lock();
        let parent = waiting.parent;
        if !state.parents.contains(&parent) {
            state.parents.push_back(parent);
        }
        let children = state.waiting.entry(parent).or_default();
        if !children.iter().any(|child| child.child == waiting.child) {
            children.push_back(waiting);
        }
        drop(state);
    }

    /// Takes the oldest child of the first parent whose oldest child `fits`, and moves the
    /// parents after it to the front.
    fn next(&self, mut fits: impl FnMut(&Waiting) -> bool) -> Option<Waiting> {
        let mut state = self.lock();
        let at = state.parents.iter().position(|parent| {
            state
                .waiting
                .get(parent)
                .and_then(VecDeque::front)
                .is_some_and(&mut fits)
        })?;
        let parent = state.parents[at];
        let children = state.waiting.get_mut(&parent)?;
        let taken = children.pop_front()?;
        if children.is_empty() {
            state.waiting.remove(&parent);
            state.parents.remove(at);
            let len = state.parents.len();
            state.parents.rotate_left(at.min(len));
        } else {
            state.parents.rotate_left(at + 1);
        }
        drop(state);
        Some(taken)
    }

    /// Puts back the child that found no slot after all, first in its parent's turn.
    fn put_back(&self, waiting: Waiting) {
        let mut state = self.lock();
        let parent = waiting.parent;
        if !state.parents.contains(&parent) {
            state.parents.push_front(parent);
        }
        state.waiting.entry(parent).or_default().push_front(waiting);
    }

    fn is_empty(&self) -> bool {
        self.lock().parents.is_empty()
    }

    /// Identifies a queued first task without taking it out before recording the stop.
    fn first_task(&self, child: ThreadId) -> Option<(ThreadId, ModelRef)> {
        self.lock().waiting.values().flatten().find_map(|waiting| {
            if waiting.child != child {
                return None;
            }
            let model = match waiting.task.as_ref()? {
                DelegatedTask::New { model, .. } => &model.0,
                DelegatedTask::Prepared(prompt) => prompt.model(),
            };
            Some((waiting.parent, model.clone()))
        })
    }

    fn remove_first_task(&self, parent: ThreadId, child: ThreadId) {
        let mut state = self.lock();
        if let Some(children) = state.waiting.get_mut(&parent) {
            children.retain(|waiting| waiting.child != child || waiting.task.is_none());
            if children.is_empty() {
                state.waiting.remove(&parent);
                state.parents.retain(|waiting| *waiting != parent);
            }
        }
    }
}

/// How the start of a child that left the queue went.
enum Start {
    Started,
    Full,
}

impl Runtime {
    /// Applies stop requests even when all slots are occupied. The admission lock is held.
    async fn stop_queued_subagents(&self) -> Result<(), RuntimeError> {
        let stops = self.inner.db.run(|db| db.queued_native_stops()).await?;
        let queue = &self.inner.subagent_queue;
        for (child, by_agent) in stops {
            let Some((parent, model)) = queue.first_task(child) else {
                continue;
            };
            let turn = self
                .inner
                .db
                .write(child, move |db, version| {
                    db.stop_native_start(child, &model, version)
                })
                .await?;
            queue.remove_first_task(parent, child);
            if let Some(turn) = turn {
                self.inner
                    .events
                    .send(InstanceEvent::ThreadChanged { thread: child });
                let content = vec![ContentBlock::Text {
                    text: crate::subagents::stopped_start(child, by_agent),
                }];
                if let Err(error) = self.wake_with_native_report(parent, turn, content).await {
                    tracing::warn!(%child, %error, "the queued subthread stop was not reported");
                }
            }
            self.inner.native_started.finish(child);
        }
        Ok(())
    }

    /// Queues the child's task and admits the queue: `Ok(true)` when the child started now,
    /// `Ok(false)` when it waits for a slot, or why its turn could not start.
    pub(crate) async fn enqueue_subagent(&self, waiting: Waiting) -> Result<bool, String> {
        let child = waiting.child;
        let queue = &self.inner.subagent_queue;
        let outcome = {
            let _one = queue.admitting.lock().await;
            queue.push(waiting);
            self.admit_locked(Some(child)).await
        };
        self.drive_subagents();
        outcome.unwrap_or(Ok(false))
    }

    pub(crate) fn queue_subagent_resume(
        &self,
        child: ThreadId,
        parent: ThreadId,
        root: Option<PathBuf>,
    ) {
        self.inner.native_started.add_resume(child);
        self.inner.subagent_queue.push(Waiting {
            child,
            parent,
            task: None,
            root,
        });
        self.drive_subagents();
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
        let queue = &self.inner.subagent_queue;
        let mut spawned = None;
        if let Err(error) = self.stop_queued_subagents().await {
            tracing::warn!(%error, "queued subthread stops could not be processed");
        }
        let mut by_root = HashMap::new();
        let total = self.inner.subagent_total().unwrap_or(0);
        loop {
            let running = match self.inner.db.run(|db| db.running_subagents()).await {
                Ok(running) => running,
                Err(error) => {
                    tracing::warn!(%error, "the running subagents could not be read");
                    return spawned;
                }
            };
            if running.total() >= total {
                return spawned;
            }
            let Some(mut waiting) = queue.next(|waiting| {
                let limit = by_root.entry(waiting.root.clone()).or_insert_with(|| {
                    self.inner
                        .live_settings(waiting.root.as_deref())
                        .ok()
                        .and_then(|settings| per_thread(&settings).ok())
                        .unwrap_or(0)
                });
                running.of(waiting.parent) < *limit
            }) else {
                return spawned;
            };
            let child = waiting.child;
            let delegated = waiting.task.is_some();
            let started = self.start_waiting(&mut waiting).await;
            let outcome = match started {
                Ok(Start::Started) => Ok(true),
                Ok(Start::Full) => {
                    queue.put_back(waiting);
                    return spawned;
                }
                Err(reason) => {
                    if !delegated {
                        tracing::warn!(%child, %reason, "the queued subthread prompts could not start");
                    } else if Some(child) != spawning {
                        self.queued_start_failed(&waiting, &reason).await;
                    }
                    Err(reason)
                }
            };
            if Some(child) == spawning {
                spawned = Some(outcome);
            }
        }
    }

    /// Admits the queue in the background while anything waits: when a turn of this runtime
    /// ends, and a moment apart for what only the database shows.
    fn drive_subagents(&self) {
        let queue = &self.inner.subagent_queue;
        if queue.is_empty() || queue.driving.swap(true, Ordering::AcqRel) {
            return;
        }
        let driving = Arc::clone(&queue.driving);
        let weak = self.downgrade();
        let mut events = self.inner.events.subscribe();
        tokio::spawn(async move {
            let mut recheck =
                tokio::time::interval_at(tokio::time::Instant::now() + RECHECK, RECHECK);
            recheck.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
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
                runtime.admit_subagents().await;
                let queue = &runtime.inner.subagent_queue;
                if queue.is_empty() {
                    driving.store(false, Ordering::Release);
                    // A spawn that joined after the check found the task still driving.
                    if queue.is_empty() || driving.swap(true, Ordering::AcqRel) {
                        return;
                    }
                }
            }
        });
    }

    /// Sends the child its task, in a turn this runtime runs, and records that the parent waits
    /// for its report. The turn is kept for a view to follow, as a woken turn.
    async fn start_waiting(&self, waiting: &mut Waiting) -> Result<Start, String> {
        let child = waiting.child;
        let Some(task) = waiting.task.take() else {
            return self.resume_subagent(child, waiting.parent).await;
        };
        let prepared = match task {
            DelegatedTask::New { prompt, model } => self
                .prepare_existing(child, crate::Prompt::text(prompt), Some(*model))
                .await
                .map_err(|error| error.to_string())?,
            DelegatedTask::Prepared(prompt) => *prompt,
        };
        let submitted = match self.submit_prepared(&prepared, true).await {
            Ok(submitted) => submitted,
            Err(RuntimeError::SubagentSlotsFull) => {
                waiting.task = Some(DelegatedTask::Prepared(Box::new(prepared)));
                return Ok(Start::Full);
            }
            Err(error) => return Err(error.to_string()),
        };
        match self.finish_prepared(prepared, submitted).await {
            Ok(crate::Sent::Started(handle)) => {
                self.inner.woken.start(child, || handle);
                Ok(Start::Started)
            }
            Ok(crate::Sent::Queued(_)) => Ok(Start::Started),
            Err(error) => Err(error.to_string()),
        }
    }

    async fn resume_subagent(&self, child: ThreadId, parent: ThreadId) -> Result<Start, String> {
        match self.resume_subagent_turn(child, parent).await {
            Ok(Some(handle)) => {
                self.inner.woken.start(child, || handle);
                Ok(Start::Started)
            }
            Ok(None) => {
                self.inner.native_started.finish_resume(child);
                Ok(Start::Started)
            }
            Err(RuntimeError::SubagentSlotsFull) => Ok(Start::Full),
            Err(error) => {
                self.inner.native_started.finish_resume(child);
                Err(error.to_string())
            }
        }
    }

    /// Ends a child from the queue whose turn could not start with a failed turn that says why,
    /// and reports the failure to its parent, which learned at the spawn only that it waited.
    async fn queued_start_failed(&self, waiting: &Waiting, reason: &str) {
        let (parent, child) = (waiting.parent, waiting.child);
        if let Some(turn) = self.record_start_failure(parent, child, reason, true).await {
            let content = vec![ContentBlock::Text {
                text: crate::subagents::failed_start(child, reason),
            }];
            if let Err(error) = self.wake_with_native_report(parent, turn, content).await {
                tracing::warn!(%child, %parent, %error, "the failed start was not reported");
            }
        }
        self.inner.native_started.finish(child);
    }
}

#[cfg(test)]
#[path = "subagent_queue_tests.rs"]
mod tests;
