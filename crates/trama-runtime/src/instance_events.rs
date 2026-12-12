//! The instance event channel (#136): what this process does to the threads of the instance,
//! for every subscriber at once, such as the app's sidebar.
//!
//! A [`crate::TurnHandle`] tells its only reader what happens inside one turn. This channel
//! tells any number of readers that a thread was created, changed, archived or deleted, that a
//! turn started or ended, and the status the thread has after it. It only carries what this
//! runtime did: a reader learns what another process did by reading the database again.
//!
//! A reader that falls behind loses the oldest events and gets
//! [`tokio::sync::broadcast::error::RecvError::Lagged`]; it should then read the threads again.

use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::{broadcast, mpsc};
use trama_core::{ThreadId, ThreadStatus, Timestamp, TurnId, WorkspaceId};

use crate::open_requests::RequestKey;
use crate::runtime::Inner;

/// How many events a slow reader can fall behind before it starts losing the oldest ones.
const CAPACITY: usize = 1024;

/// Something this runtime did to a thread of the instance.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum InstanceEvent {
    /// A new thread, in the workspace.
    ThreadCreated {
        thread: ThreadId,
        workspace: WorkspaceId,
    },
    /// The thread changed, such as its title.
    ThreadChanged { thread: ThreadId },
    /// A tag of the instance was created, renamed, recolored or deleted (#145).
    TagsChanged,
    /// The manual sidebar order has been saved.
    ThreadOrderChanged,
    /// The thread moved to the archive.
    ThreadArchived { thread: ThreadId },
    /// The thread came back from the archive (L53).
    ThreadUnarchived { thread: ThreadId },
    /// The thread was deleted, with everything of it.
    ThreadDeleted { thread: ThreadId },
    /// A turn of the thread started to run in this runtime.
    TurnStarted { thread: ThreadId, turn: TurnId },
    /// The start sync has finished and readers can look up the turn's base.
    TurnBaseChanged { thread: ThreadId },
    /// A turn of the thread that ran in this runtime ended, whatever the outcome.
    TurnEnded { thread: ThreadId, turn: TurnId },
    /// The status of the thread after a turn started or ended.
    StatusChanged {
        thread: ThreadId,
        status: ThreadStatus,
    },
    /// The person opened the thread, which is no longer unread.
    ThreadOpened { thread: ThreadId },
    /// A request of the turn waits for the person (#138), in
    /// [`crate::Runtime::open_requests`].
    RequestOpened {
        thread: ThreadId,
        request: RequestKey,
    },
    /// The request no longer waits: someone answered it, the agent withdrew it or its turn ended.
    RequestClosed {
        thread: ThreadId,
        request: RequestKey,
    },
    /// The turn waits for the provider's usage limit to reset, and resumes alone at `resume_at`.
    TurnWaiting {
        thread: ThreadId,
        turn: TurnId,
        resume_at: Timestamp,
    },
    /// The usage limit reset, and the turn that waited for it runs again.
    TurnResumed { thread: ThreadId, turn: TurnId },
    /// Who wrote the lines of the files changed (#209), in [`crate::Runtime::line_authors`]: by
    /// the absolute paths, through symbolic links.
    LineAuthorsChanged { paths: Vec<std::path::PathBuf> },
    /// A highlight of the thread was added or deleted (#149), in
    /// [`crate::Runtime::highlights`].
    HighlightsChanged { thread: ThreadId },
    /// A terminal of the thread opened, ended, went to the background or came back inline
    /// (#146), in [`crate::Runtime::terminals`].
    TerminalsChanged { thread: ThreadId },
    /// A project was attached to the thread or taken out of it (#150), in
    /// [`crate::Runtime::thread_attachments`].
    AttachmentsChanged { thread: ThreadId },
    /// The adapter or the login of an agent changed (#212), in [`crate::Runtime::agent_states`].
    AgentsChanged,
    /// A local model server's probe finished (#213).
    LocalModelServersChanged,
    /// A provider's key or login, or a provider of the settings, changed (#228): the model
    /// selector reads its catalog again.
    ProvidersChanged,
}

/// The sending side of the channel, shared by everything the runtime runs.
#[derive(Debug, Clone)]
pub struct InstanceEvents {
    sender: broadcast::Sender<InstanceEvent>,
    inboxes: Arc<Mutex<Vec<mpsc::UnboundedSender<InstanceEvent>>>>,
}

impl Default for InstanceEvents {
    fn default() -> Self {
        Self {
            sender: broadcast::channel(CAPACITY).0,
            inboxes: Arc::default(),
        }
    }
}

impl InstanceEvents {
    /// A new reader, which hears the events sent from now on.
    pub fn subscribe(&self) -> broadcast::Receiver<InstanceEvent> {
        self.sender.subscribe()
    }

    /// Starts an Inbox from its open requests and queues subsequent notification events, even
    /// while the Inbox is waiting on the database.
    pub(crate) fn subscribe_inbox(
        &self,
        pending: impl FnOnce() -> Vec<InstanceEvent>,
    ) -> mpsc::UnboundedReceiver<InstanceEvent> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut inboxes = self.inboxes.lock().unwrap_or_else(PoisonError::into_inner);
        for event in pending() {
            let _ = sender.send(event);
        }
        inboxes.push(sender);
        receiver
    }

    /// Sends the event to every reader; without readers, nobody hears it.
    pub fn send(&self, event: InstanceEvent) {
        if matches!(
            event,
            InstanceEvent::RequestOpened { .. }
                | InstanceEvent::RequestClosed { .. }
                | InstanceEvent::ThreadCreated { .. }
                | InstanceEvent::ThreadDeleted { .. }
                | InstanceEvent::TurnEnded { .. }
                | InstanceEvent::TurnWaiting { .. }
        ) {
            self.inboxes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .retain(|sender| sender.send(event.clone()).is_ok());
        }
        let _ = self.sender.send(event);
    }
}

/// Tells the readers that the turn started, and that the thread is running.
pub fn turn_started(inner: &Inner, thread: ThreadId, turn: TurnId) {
    inner
        .events
        .send(InstanceEvent::TurnStarted { thread, turn });
    inner.events.send(InstanceEvent::StatusChanged {
        thread,
        status: ThreadStatus::Running,
    });
}

/// Tells the readers that the turn ended, after the Inbox keeps what it tells (L58), and the
/// status the thread has now, read from the database. A status that cannot be read is left out, with a warning in the log.
pub async fn turn_ended(inner: &Inner, thread: ThreadId, turn: TurnId) {
    crate::land::turn_ended(inner, thread, turn).await;
    crate::inbox::notify(inner, InstanceEvent::TurnEnded { thread, turn }).await;
    match inner.db.run(move |db| db.thread_status(thread)).await {
        Ok(status) => inner
            .events
            .send(InstanceEvent::StatusChanged { thread, status }),
        Err(error) => {
            tracing::warn!(%thread, %error, "the status of the thread could not be read");
        }
    }
}

#[cfg(test)]
#[path = "instance_events_tests.rs"]
mod tests;
