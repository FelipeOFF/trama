//! The requests that wait for the person (#138): the agent's permission requests and questions,
//! the MCP servers' questions and the Trama's confirmations, open for any view of the runtime.
//!
//! A turn's events go to its only reader, the [`crate::TurnHandle`]. With
//! [`crate::Options::with_open_requests`], the runtime also keeps each request it sees on the way,
//! so the thread view or the Inbox can answer it, after the reader dropped it too. The instance
//! channel tells every reader when a request opens and when it closes: answered by anyone,
//! withdrawn by the agent, or left behind by the end of its turn. The prompts take one answer
//! only, so between two views the first wins and the second gets the request as no longer open.
//!
//! Without the option, the runtime keeps nothing, and a request its reader drops is answered as
//! before: `cancelled` for the agent, `decline` for the server, and the tool does not run.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::mpsc;
use trama_acp::RequestId;
use trama_core::{ThreadId, TurnId};
use trama_llm::CancellationToken;

use crate::instance_events::InstanceEvent;
use crate::runtime::Inner;
use crate::{ConfirmationPrompt, ElicitationPrompt, McpElicitationPrompt, PermissionPrompt};
use crate::{Runtime, TurnEvent};

/// Which open request, among the ones of the runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RequestKey(u64);

impl RequestKey {
    /// The key as a number, unique among the requests of the runtime.
    pub const fn get(self) -> u64 {
        self.0
    }
}

/// A request that waits for the person, answered through its prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PersonRequest {
    /// The agent asks to run something.
    Permission(Box<PermissionPrompt>),
    /// The agent asks a question: a form or a page.
    Elicitation(Box<ElicitationPrompt>),
    /// An MCP server asks a question.
    McpElicitation(McpElicitationPrompt),
    /// A tool of the Trama asks before it runs.
    Confirmation(ConfirmationPrompt),
}

impl PersonRequest {
    /// Identifies this occurrence even when two requests have identical contents.
    pub(crate) fn identity(&self) -> usize {
        match self {
            Self::Permission(prompt) => prompt.identity(),
            Self::Elicitation(prompt) => prompt.identity(),
            Self::McpElicitation(prompt) => prompt.identity(),
            Self::Confirmation(prompt) => prompt.identity(),
        }
    }

    pub(crate) fn of(event: &TurnEvent) -> Option<Self> {
        Some(match event {
            TurnEvent::Permission(prompt) => Self::Permission(Box::new(prompt.clone())),
            TurnEvent::Elicitation(prompt) => Self::Elicitation(Box::new(prompt.clone())),
            TurnEvent::McpElicitation(prompt) => Self::McpElicitation(prompt.clone()),
            TurnEvent::Confirmation(prompt) => Self::Confirmation(prompt.clone()),
            _ => return None,
        })
    }

    /// A handle that answers the request while its turn's reader still holds it, and does not
    /// keep it open after (#138).
    pub(crate) fn downgrade(&self) -> WeakRequest {
        match self {
            Self::Permission(prompt) => WeakRequest::Permission(Box::new(prompt.downgrade())),
            Self::Elicitation(prompt) => WeakRequest::Elicitation(Box::new(prompt.downgrade())),
            Self::McpElicitation(prompt) => WeakRequest::McpElicitation(prompt.downgrade()),
            Self::Confirmation(prompt) => WeakRequest::Confirmation(prompt.downgrade()),
        }
    }

    /// Whether the request still waits for an answer.
    pub fn is_pending(&self) -> bool {
        match self {
            Self::Permission(prompt) => prompt.is_pending(),
            Self::Elicitation(prompt) => prompt.is_pending(),
            Self::McpElicitation(prompt) => prompt.is_pending(),
            Self::Confirmation(prompt) => prompt.is_pending(),
        }
    }

    /// What fires when someone answers the request.
    pub(crate) fn answered(&self) -> CancellationToken {
        match self {
            Self::Permission(prompt) => prompt.answered(),
            Self::Elicitation(prompt) => prompt.answered(),
            Self::McpElicitation(prompt) => prompt.answered(),
            Self::Confirmation(prompt) => prompt.answered(),
        }
    }

    /// The agent's id of the request, which it gives when it withdraws the request.
    pub(crate) const fn agent_id(&self) -> Option<&RequestId> {
        match self {
            Self::Permission(prompt) => Some(&prompt.request().id),
            Self::Elicitation(prompt) => Some(&prompt.request().id),
            Self::McpElicitation(_) | Self::Confirmation(_) => None,
        }
    }
}

/// A request that the handle does not keep open, from [`PersonRequest::downgrade`].
#[derive(Debug, Clone)]
pub enum WeakRequest {
    Permission(Box<crate::agent_requests::WeakPermission>),
    Elicitation(Box<crate::agent_requests::WeakElicitation>),
    McpElicitation(crate::mcp_elicitation::WeakMcpElicitation),
    Confirmation(crate::isolation::tool::WeakConfirmation),
}

impl WeakRequest {
    /// The request, while some prompt of it lives.
    pub(crate) fn upgrade(&self) -> Option<PersonRequest> {
        Some(match self {
            Self::Permission(weak) => PersonRequest::Permission(Box::new(weak.upgrade()?)),
            Self::Elicitation(weak) => PersonRequest::Elicitation(Box::new(weak.upgrade()?)),
            Self::McpElicitation(weak) => PersonRequest::McpElicitation(weak.upgrade()?),
            Self::Confirmation(weak) => PersonRequest::Confirmation(weak.upgrade()?),
        })
    }
}

/// A request open in a thread, as any view of the runtime reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct OpenRequest {
    pub key: RequestKey,
    pub thread: ThreadId,
    pub turn: TurnId,
    pub request: PersonRequest,
}

/// An open request and what stops the wait for its answer when it closes otherwise.
#[derive(Debug)]
struct Entry {
    open: OpenRequest,
    closed: CancellationToken,
}

/// The requests open in this runtime, in the order they opened.
#[derive(Debug, Default)]
pub struct OpenRequests {
    next: AtomicU64,
    open: Mutex<BTreeMap<RequestKey, Entry>>,
}

impl OpenRequests {
    fn lock(&self) -> std::sync::MutexGuard<'_, BTreeMap<RequestKey, Entry>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The thread's open requests, in the order they opened.
    pub fn of(&self, thread: ThreadId) -> Vec<OpenRequest> {
        self.lock()
            .values()
            .filter(|entry| entry.open.thread == thread && entry.open.request.is_pending())
            .map(|entry| entry.open.clone())
            .collect()
    }

    pub(crate) fn get(&self, thread: ThreadId, key: RequestKey) -> Option<OpenRequest> {
        self.lock()
            .get(&key)
            .filter(|entry| entry.open.thread == thread && entry.open.request.is_pending())
            .map(|entry| entry.open.clone())
    }

    pub(crate) fn inbox_events(&self) -> Vec<InstanceEvent> {
        self.lock()
            .values()
            .filter(|entry| entry.open.request.is_pending())
            .map(|entry| InstanceEvent::RequestOpened {
                thread: entry.open.thread,
                request: entry.open.key,
            })
            .collect()
    }

    /// Whether the thread has a request open.
    pub fn waits(&self, thread: ThreadId) -> bool {
        self.lock()
            .values()
            .any(|entry| entry.open.thread == thread && entry.open.request.is_pending())
    }

    /// The threads waiting for a response, read together for the sidebar.
    pub fn waiting_threads(&self) -> HashSet<ThreadId> {
        self.lock()
            .values()
            .filter(|entry| entry.open.request.is_pending())
            .map(|entry| entry.open.thread)
            .collect()
    }

    /// Keeps the request open and tells the readers, until someone answers it; its key, unless
    /// it no longer waited.
    pub(crate) fn open(
        inner: &Arc<Inner>,
        thread: ThreadId,
        turn: TurnId,
        request: PersonRequest,
    ) -> Option<RequestKey> {
        if !request.is_pending() {
            return None;
        }
        let key = RequestKey(inner.requests.next.fetch_add(1, Ordering::Relaxed));
        let answered = request.answered();
        let closed = CancellationToken::new();
        inner.requests.lock().insert(
            key,
            Entry {
                open: OpenRequest {
                    key,
                    thread,
                    turn,
                    request,
                },
                closed: closed.clone(),
            },
        );
        inner.events.send(InstanceEvent::RequestOpened {
            thread,
            request: key,
        });
        let inner = Arc::clone(inner);
        tokio::spawn(async move {
            tokio::select! {
                () = answered.cancelled() => inner.requests.close(&inner, |open| open.key == key),
                () = closed.cancelled() => {}
            }
        });
        Some(key)
    }

    /// Closes the open requests that match, and tells the readers.
    pub(crate) fn close(&self, inner: &Inner, matches: impl Fn(&OpenRequest) -> bool) {
        let closed: Vec<Entry> = {
            let mut open = self.lock();
            let keys: Vec<RequestKey> = open
                .values()
                .filter(|entry| matches(&entry.open))
                .map(|entry| entry.open.key)
                .collect();
            let closed = keys.iter().filter_map(|key| open.remove(key)).collect();
            drop(open);
            closed
        };
        for entry in closed {
            entry.closed.cancel();
            inner.events.send(InstanceEvent::RequestClosed {
                thread: entry.open.thread,
                request: entry.open.key,
            });
        }
    }
}

/// Puts the runtime between the turn and its reader: the events pass in order, and on the way the
/// runtime tells the instance's readers that the turn waits for the usage limit or resumed, and
/// keeps the requests open if it keeps them. Returns the reader's side.
pub fn between(
    inner: &Arc<Inner>,
    thread: ThreadId,
    turn: TurnId,
    mut from_turn: mpsc::UnboundedReceiver<TurnEvent>,
) -> mpsc::UnboundedReceiver<TurnEvent> {
    let (to_reader, reader) = mpsc::unbounded_channel();
    let inner = Arc::clone(inner);
    tokio::spawn(async move {
        let mut turn = turn;
        while let Some(event) = from_turn.recv().await {
            turn = observe(&inner, thread, turn, &event);
            // A reader that stopped reading leaves the rest to the other views.
            let _ = to_reader.send(event);
        }
        inner.requests.close(&inner, |open| open.turn == turn);
        if let Some(published) = &inner.published {
            published.close_turn(turn);
        }
    });
    reader
}

/// What the event tells the instance, and the turn that runs after it.
fn observe(inner: &Arc<Inner>, thread: ThreadId, turn: TurnId, event: &TurnEvent) -> TurnId {
    match event {
        TurnEvent::Resumed => inner
            .events
            .send(InstanceEvent::TurnResumed { thread, turn }),
        TurnEvent::Withdrawn(id) => {
            inner.requests.close(inner, |open| {
                open.turn == turn && open.request.agent_id() == Some(id)
            });
            if let Some(published) = &inner.published {
                published.withdraw(turn, id);
            }
        }
        TurnEvent::NextTurn { ended, next } => {
            inner.requests.close(inner, |open| open.turn == ended.id);
            if let Some(published) = &inner.published {
                published.close_turn(ended.id);
            }
            return next.turn.id;
        }
        event => {
            if let Some(request) = PersonRequest::of(event) {
                if let Some(published) = &inner.published {
                    published.open(thread, turn, &request, inner.secrets.redactions());
                }
                if inner.open_requests {
                    OpenRequests::open(inner, thread, turn, request);
                }
            }
        }
    }
    turn
}

impl Runtime {
    /// Leaves the request of the event to the open app, for a reader that cannot ask the person,
    /// as the CLI without a terminal or with `--json` (#180), and returns when the wait ends.
    ///
    /// The request stays open while the app hears it, until the app answers it. With no app on
    /// the socket, or when the app closes, the request is dropped and answered as before:
    /// `cancelled` for the agent, `decline` for an MCP server, and the tool does not run. `heard`
    /// learns, once, whether the app heard the request. An event that is not a request, or a
    /// runtime opened without [`crate::Options::with_requests_to_app`], drops it at once.
    pub async fn wait_for_app(&self, event: TurnEvent, heard: impl FnOnce(bool)) {
        let Some(request) = PersonRequest::of(&event) else {
            return;
        };
        drop(event);
        match &self.inner.published {
            Some(published) => published.wait_for_app(request, heard).await,
            None => heard(false),
        }
    }

    /// The requests open in the thread, the oldest first, for a view to answer (#138). Only a
    /// runtime opened with [`crate::Options::with_open_requests`] keeps them.
    pub fn open_requests(&self, thread: ThreadId) -> Vec<OpenRequest> {
        self.inner.requests.of(thread)
    }
}
