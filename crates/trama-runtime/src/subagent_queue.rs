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
const RECHECK: Duration = Duration::from_millis(250);

/// The limits of the settings; a value of the wrong type is refused with its key.
pub fn limits(settings: &Settings) -> Result<SubagentLimits, SettingsError> {
    Ok(SubagentLimits {
        per_thread: settings
            .get(MAX_PER_THREAD_SETTING)?
            .unwrap_or(DEFAULT_PER_THREAD),
        total: settings.get(MAX_TOTAL_SETTING)?.unwrap_or(DEFAULT_TOTAL),
    })
}

/// Refuses a spawn while a limit is 0, or while the limits do not hold, with why.
pub fn refuse_paused(settings: &Settings) -> Result<(), RuntimeError> {
    let refused = |reason: String| RuntimeError::SubagentRefused { reason };
    if limits(settings)
        .map_err(|error| refused(error.to_string()))?
        .paused()
    {
        return Err(refused(SPAWNING_PAUSED.to_owned()));
    }
    Ok(())
}

/// A child waiting for a slot, with what its first turn needs.
#[derive(Debug, Clone)]
pub struct Waiting {
    pub child: ThreadId,
    pub parent: ThreadId,
    pub task: String,
    pub model: (ModelRef, Prepared),
    /// The root of the parent's workspace, whose settings hold the limits.
    pub root: Option<PathBuf>,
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
        state.waiting.entry(parent).or_default().push_back(waiting);
    }

    /// Takes the oldest child of the first parent whose oldest child `fits`, and moves the
    /// parents after it to the front.
    fn next(&self, fits: impl Fn(&Waiting) -> bool) -> Option<Waiting> {
        let mut state = self.lock();
        let at = state.parents.iter().position(|parent| {
            state
                .waiting
                .get(parent)
                .and_then(VecDeque::front)
                .is_some_and(&fits)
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
}

/// How the start of a child that left the queue went.
enum Start {
    Started,
    Full,
}

impl Runtime {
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
        loop {
            let running = match self.inner.db.run(|db| db.running_subagents()).await {
                Ok(running) => running,
                Err(error) => {
                    tracing::warn!(%error, "the running subagents could not be read");
                    return spawned;
                }
            };
            let Some(waiting) = queue.next(|waiting| {
                running.admits(
                    waiting.parent,
                    self.subagent_limits(waiting.root.as_deref()),
                )
            }) else {
                return spawned;
            };
            let limits = self.subagent_limits(waiting.root.as_deref());
            let child = waiting.child;
            let started = self
                .start_child(child, waiting.task.clone(), waiting.model.clone(), limits)
                .await;
            let outcome = match started {
                Ok(Start::Started) => Ok(true),
                Ok(Start::Full) => {
                    queue.put_back(waiting);
                    return spawned;
                }
                Err(reason) => {
                    if Some(child) != spawning {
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

    /// The limits for a child of the workspace at the root; settings that do not hold leave the
    /// defaults, and the spawn says why.
    fn subagent_limits(&self, root: Option<&std::path::Path>) -> SubagentLimits {
        self.inner
            .live_settings(root)
            .ok()
            .and_then(|settings| limits(&settings).ok())
            .unwrap_or(SubagentLimits {
                per_thread: DEFAULT_PER_THREAD,
                total: DEFAULT_TOTAL,
            })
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
                    () = tokio::time::sleep(RECHECK) => {}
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
    async fn start_child(
        &self,
        child: ThreadId,
        task: String,
        model: (ModelRef, Prepared),
        limits: SubagentLimits,
    ) -> Result<Start, String> {
        match self
            .prompt_native_task(child, crate::Prompt::text(task), model, limits)
            .await
        {
            Ok(crate::Sent::Started(handle)) => {
                self.inner.woken.start(child, || handle);
                Ok(Start::Started)
            }
            Ok(crate::Sent::Queued(_)) => Ok(Start::Started),
            Err(RuntimeError::SubagentSlotsFull) => Ok(Start::Full),
            Err(error) => Err(error.to_string()),
        }
    }

    /// Ends a child from the queue whose turn could not start with a failed turn that says why,
    /// and reports the failure to its parent, which learned at the spawn only that it waited.
    async fn queued_start_failed(&self, waiting: &Waiting, reason: &str) {
        let (parent, child) = (waiting.parent, waiting.child);
        if let Err(error) = self
            .inner
            .db
            .write(child, move |db, _| db.expect_native_report(child))
            .await
        {
            tracing::warn!(%child, %error, "the failed start of the subthread was not recorded");
        }
        self.record_start_failure(parent, child, reason).await;
        let content = vec![ContentBlock::Text {
            text: crate::subagents::failed_start(child, reason),
        }];
        if let Err(error) = self.wake_with_native_report(parent, child, content).await {
            tracing::warn!(%child, %parent, %error, "the failed start was not reported");
        }
        self.inner.native_started.finish(child);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn waiting(parent: ThreadId) -> Waiting {
        Waiting {
            child: ThreadId::new(),
            parent,
            task: String::new(),
            model: (
                ModelRef::new("anthropic", "claude-opus-5-5"),
                Prepared::Agent(Err(trama_acp::Failure::new(
                    trama_core::FailureCategory::Internal,
                    "unused",
                ))),
            ),
            root: None,
        }
    }

    #[test]
    fn the_slots_go_to_the_parents_in_turn() {
        let queue = Queue::default();
        let (first, second) = (ThreadId::new(), ThreadId::new());
        let a = [waiting(first), waiting(first)];
        let b = waiting(second);
        let order = [a[0].child, b.child, a[1].child];
        for one in [a[0].clone(), a[1].clone(), b] {
            queue.push(one);
        }

        let taken: Vec<ThreadId> =
            std::iter::from_fn(|| queue.next(|_| true).map(|one| one.child)).collect();

        assert_eq!(taken, order);
        assert!(queue.is_empty());
    }

    #[test]
    fn a_parent_at_its_limit_lets_the_next_one_through() {
        let queue = Queue::default();
        let (first, second) = (ThreadId::new(), ThreadId::new());
        let blocked = waiting(first);
        let free = waiting(second);
        let expected = free.child;
        queue.push(blocked);
        queue.push(free);

        let taken = queue.next(|one| one.parent == second).unwrap();

        assert_eq!(taken.child, expected);
        assert!(queue.next(|one| one.parent == second).is_none());
        assert!(!queue.is_empty());
    }
}
