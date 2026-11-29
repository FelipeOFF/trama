//! The requests of a runtime of its own, shown in the app (#138): a CLI that runs alone tells the
//! open app the requests that wait for the person, and the app can answer them.
//!
//! The CLI runs alone when the app was closed as it started, or for `--sandbox` (L44). While one
//! of its requests waits, the runtime looks for the app on the instance's socket, now and again
//! until one answers, and tells it each request that opens and each one that closes. An app that
//! opens later hears the ones still open when it connects. The app keeps them among its own open
//! requests, for its thread view and its Inbox, and sends back the answer of the person.
//!
//! The runtime never keeps a request open for the app: it holds only a weak handle, so a request
//! that the CLI's reader drops is answered as before, and closes in the app too. Both processes
//! can answer the same request, and the prompt takes one answer only: the first one wins, and the
//! other finds the request no longer open.
//!
//! A reader that cannot ask the person, as the CLI without a terminal or with `--json`, leaves the
//! request to the app with [`crate::Runtime::wait_for_app`] (#180): it stays open while the app
//! answers on the socket, and is dropped, `cancelled` for the agent, once no app does.

use std::collections::{BTreeMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use tokio::sync::watch;
use trama_acp::RequestId;
use trama_core::{Redactions, ThreadId, TurnId};
use trama_llm::CancellationToken;

use super::Client;
use super::server::redact_event;
use super::wire::{self, AnswerResult, Answered, PublishedNote, WireEvent};
use crate::Instance;
use crate::open_requests::{PersonRequest, WeakRequest};

/// How long the runtime waits before it looks for the app again, while a request waits and no
/// app answers on the socket.
const RETRY: Duration = Duration::from_millis(500);

/// Whether the app hears the requests of this runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AppState {
    /// A request opened, and the runtime is still looking for the app on the socket.
    Looking,
    /// The app answered on the socket and hears the requests.
    Open,
    /// No app answered, or the one that did closed the connection.
    Closed,
}

/// The requests of this runtime that the app can answer, and the task that tells the app.
#[derive(Debug)]
pub struct Published {
    next: AtomicU64,
    open: Mutex<BTreeMap<u64, Entry>>,
    changed: watch::Sender<()>,
    app: watch::Sender<AppState>,
    /// Stops the task that tells the app, when the runtime goes away.
    stopped: CancellationToken,
}

/// An open request, in the form the app gets, and the handle that answers it.
#[derive(Debug)]
struct Entry {
    note: Arc<PublishedNote>,
    request: WeakRequest,
    agent_id: Option<RequestId>,
    closed: CancellationToken,
}

impl Published {
    /// Starts telling the app of the instance the requests that open. Runs inside a tokio
    /// runtime.
    pub(crate) fn start(instance: Instance) -> Arc<Self> {
        let published = Arc::new(Self {
            next: AtomicU64::new(0),
            open: Mutex::new(BTreeMap::new()),
            changed: watch::channel(()).0,
            app: watch::channel(AppState::Closed).0,
            stopped: CancellationToken::new(),
        });
        tokio::spawn(tell_the_app(Arc::downgrade(&published), instance));
        published
    }

    fn lock(&self) -> MutexGuard<'_, BTreeMap<u64, Entry>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Offers the request to the app until it closes: answered here or there, dropped by its
    /// reader, withdrawn by the agent or left behind by the end of its turn.
    pub(crate) fn open(
        self: &Arc<Self>,
        thread: ThreadId,
        turn: TurnId,
        request: &PersonRequest,
        redactions: &Redactions,
    ) {
        if !request.is_pending() {
            return;
        }
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        let settled = request.answered();
        let agent_id = request.agent_id().cloned();
        let weak = request.downgrade();
        let mut event = WireEvent::for_request(request, key);
        redact_event(&mut event, redactions);
        let closed = CancellationToken::new();
        // Whoever leaves the request to the app waits until the runtime looked for it again.
        self.app.send_if_modified(|state| {
            let looking = *state == AppState::Closed;
            if looking {
                *state = AppState::Looking;
            }
            looking
        });
        self.lock().insert(
            key,
            Entry {
                note: Arc::new(PublishedNote {
                    key,
                    thread,
                    turn,
                    event,
                }),
                request: weak,
                agent_id,
                closed: closed.clone(),
            },
        );
        self.changed.send_replace(());
        let published = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::select! {
                () = settled.cancelled() => {
                    if let Some(published) = published.upgrade() {
                        published.close(|entry| entry.note.key == key);
                    }
                }
                () = closed.cancelled() => {}
            }
        });
    }

    /// Stops offering the requests of the turn.
    pub(crate) fn close_turn(&self, turn: TurnId) {
        self.close(|entry| entry.note.turn == turn);
    }

    /// Stops offering the request the agent withdrew in the turn.
    pub(crate) fn withdraw(&self, turn: TurnId, id: &RequestId) {
        self.close(|entry| entry.note.turn == turn && entry.agent_id.as_ref() == Some(id));
    }

    fn close(&self, matches: impl Fn(&Entry) -> bool) {
        let closed: Vec<Entry> = {
            let mut open = self.lock();
            let keys: Vec<u64> = open
                .values()
                .filter(|entry| matches(entry))
                .map(|entry| entry.note.key)
                .collect();
            let closed = keys.iter().filter_map(|key| open.remove(key)).collect();
            drop(open);
            closed
        };
        if closed.is_empty() {
            return;
        }
        for entry in closed {
            entry.closed.cancel();
        }
        self.changed.send_replace(());
    }

    /// Keeps the request open while the app hears it, until someone answers it; it is dropped,
    /// and answered as when its reader drops it, once no app answers on the socket. `heard`
    /// learns, once, whether the app heard the request.
    pub(crate) async fn wait_for_app(&self, request: PersonRequest, heard: impl FnOnce(bool)) {
        let answered = request.answered();
        let mut app = self.app.subscribe();
        let mut heard = Some(heard);
        let mut tell = |open: bool| {
            if let Some(heard) = heard.take() {
                heard(open);
            }
        };
        loop {
            let state = *app.borrow_and_update();
            if !request.is_pending() {
                // Only the app answers a request its reader left to it.
                tell(true);
                return;
            }
            match state {
                AppState::Closed => {
                    tell(false);
                    return;
                }
                AppState::Open => tell(true),
                AppState::Looking => {}
            }
            tokio::select! {
                () = answered.cancelled() => {}
                () = self.stopped.cancelled() => return,
                changed = app.changed() => if changed.is_err() { return },
            }
        }
    }

    /// The requests still open, as the app gets them.
    fn notes(&self) -> Vec<Arc<PublishedNote>> {
        self.lock()
            .values()
            .map(|entry| Arc::clone(&entry.note))
            .collect()
    }

    fn is_empty(&self) -> bool {
        self.lock().is_empty()
    }

    /// Answers the request with the answer the person gave in the app. A request answered here
    /// first, or gone, takes nothing.
    fn answer(&self, answered: Answered) -> bool {
        let request = self
            .lock()
            .get(&answered.key)
            .and_then(|entry| entry.request.upgrade());
        let Some(request) = request else {
            tracing::debug!(
                key = answered.key,
                "the app answered a request that is no longer open"
            );
            return false;
        };
        let accepted = wire::answer(&request, answered.answer);
        if !accepted {
            tracing::debug!(
                key = answered.key,
                "the request did not take the app's answer"
            );
        }
        accepted
    }
}

impl Drop for Published {
    fn drop(&mut self) {
        self.stopped.cancel();
    }
}

/// Looks for the app while a request waits, and tells it the requests while it answers. It holds
/// the requests weakly, so it ends once the runtime goes away.
async fn tell_the_app(published: Weak<Published>, instance: Instance) {
    let Some((stopped, mut changes)) = published
        .upgrade()
        .map(|current| (current.stopped.clone(), current.changed.subscribe()))
    else {
        return;
    };
    loop {
        // Nothing to tell while no request waits.
        loop {
            let Some(current) = published.upgrade() else {
                return;
            };
            changes.borrow_and_update();
            if !current.is_empty() {
                break;
            }
            drop(current);
            tokio::select! {
                () = stopped.cancelled() => return,
                changed = changes.changed() => if changed.is_err() { return },
            }
        }
        let client = tokio::select! {
            () = stopped.cancelled() => return,
            client = Client::connect(&instance) => client,
        };
        let Some(client) = client else {
            if let Some(current) = published.upgrade() {
                current.app.send_replace(AppState::Closed);
            }
            tokio::select! {
                () = stopped.cancelled() => return,
                () = tokio::time::sleep(RETRY) => {}
            }
            continue;
        };
        tracing::info!("the requests that wait for the person show in the app too");
        if let Some(current) = published.upgrade() {
            current.app.send_replace(AppState::Open);
        }
        let told = tell(&published, &client, &mut changes, &stopped).await;
        if let Some(current) = published.upgrade() {
            current.app.send_replace(AppState::Closed);
        }
        if !told {
            return;
        }
        tracing::info!("the app closed the connection; its requests no longer show there");
    }
}

/// Tells the app each request that opens and each one that closes, and passes on its answers,
/// until the connection ends; false when the runtime went away.
async fn tell(
    published: &Weak<Published>,
    client: &Client,
    changes: &mut watch::Receiver<()>,
    stopped: &CancellationToken,
) -> bool {
    let mut answers = client.published_answers();
    let mut told = HashSet::new();
    loop {
        let Some(current) = published.upgrade() else {
            return false;
        };
        changes.borrow_and_update();
        let notes = current.notes();
        drop(current);
        let open: HashSet<u64> = notes.iter().map(|note| note.key).collect();
        for note in notes {
            if told.insert(note.key) {
                client.publish(&note);
            }
        }
        told.retain(|key| {
            let still = open.contains(key);
            if !still {
                client.unpublish(*key);
            }
            still
        });
        tokio::select! {
            () = stopped.cancelled() => return false,
            changed = changes.changed() => if changed.is_err() { return false },
            answered = answers.recv() => match answered {
                Some(answered) => {
                    if let Some(current) = published.upgrade() {
                        let key = answered.key;
                        let accepted = current.answer(answered);
                        client.published_result(&AnswerResult { key, accepted });
                    }
                }
                None => return true,
            },
        }
    }
}
