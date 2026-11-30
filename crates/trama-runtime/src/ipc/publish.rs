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

/// The first attempt to deliver this request to the app.
#[derive(Debug, Clone)]
enum Delivery {
    Looking,
    Sent(CancellationToken),
    Unavailable,
}

impl Delivery {
    fn can_remirror(&self) -> bool {
        match self {
            Self::Looking => true,
            Self::Sent(closed) => !closed.is_cancelled(),
            Self::Unavailable => false,
        }
    }
}

/// The requests of this runtime that the app can answer, and the task that tells the app.
#[derive(Debug)]
pub struct Published {
    next: AtomicU64,
    open: Mutex<BTreeMap<u64, Entry>>,
    changed: watch::Sender<()>,
    /// Stops the task that tells the app, when the runtime goes away.
    stopped: CancellationToken,
}

/// An open request, in the form the app gets, and the handle that answers it.
#[derive(Debug)]
struct Entry {
    note: PublishedNote,
    request: WeakRequest,
    identity: usize,
    agent_id: Option<RequestId>,
    closed: CancellationToken,
    delivery: watch::Sender<Delivery>,
    delegated: bool,
}

impl Published {
    /// Starts telling the app of the instance the requests that open. Runs inside a tokio
    /// runtime.
    pub(crate) fn start(instance: Instance) -> Arc<Self> {
        let published = Arc::new(Self {
            next: AtomicU64::new(0),
            open: Mutex::new(BTreeMap::new()),
            changed: watch::channel(()).0,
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
        let settled = request.answered();
        let agent_id = request.agent_id().cloned();
        let weak = request.downgrade();
        let mut open = self.lock();
        let key = self.next.fetch_add(1, Ordering::Relaxed);
        let mut event = WireEvent::for_request(request, key);
        redact_event(&mut event, redactions);
        let closed = CancellationToken::new();
        open.insert(
            key,
            Entry {
                note: PublishedNote {
                    key,
                    thread,
                    turn,
                    event,
                },
                request: weak,
                identity: request.identity(),
                agent_id,
                closed: closed.clone(),
                delivery: watch::channel(Delivery::Looking).0,
                delegated: false,
            },
        );
        drop(open);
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
        let Some(mut delivery) = self.delegate(&request) else {
            heard(false);
            return;
        };
        let state = delivery
            .wait_for(|state| !matches!(state, Delivery::Looking))
            .await
            .ok()
            .as_deref()
            .cloned();
        let Some(Delivery::Sent(disconnected)) = state else {
            heard(false);
            return;
        };
        heard(true);
        let answered = request.answered();
        tokio::select! {
            () = answered.cancelled() => {},
            () = disconnected.cancelled() => {},
            _ = delivery.wait_for(|_| false) => {},
        }
    }

    fn delegate(&self, request: &PersonRequest) -> Option<watch::Receiver<Delivery>> {
        let mut open = self.lock();
        let entry = open
            .values_mut()
            .find(|entry| entry.identity == request.identity())?;
        entry.delegated = true;
        let delivery = entry.delivery.subscribe();
        drop(open);
        self.changed.send_replace(());
        Some(delivery)
    }

    fn unavailable(&self, through: u64) {
        for entry in self.lock().range(..=through).map(|(_, entry)| entry) {
            entry.delivery.send_if_modified(|delivery| {
                if matches!(delivery, Delivery::Looking) {
                    *delivery = Delivery::Unavailable;
                    return true;
                }
                false
            });
        }
    }

    /// Mirrors the open requests once on this connection. A delegated request belongs to its
    /// first connection even if the CLI's waiter has not woken up since it closed.
    fn mirror(&self, client: &Client, told: &mut HashSet<u64>, disconnected: &CancellationToken) {
        let open = self.lock();
        for (&key, entry) in open.iter().filter(|(_, entry)| entry.can_remirror()) {
            if told.insert(key) {
                entry.delivery.send_if_modified(|delivery| {
                    if matches!(delivery, Delivery::Looking) {
                        *delivery = Delivery::Sent(disconnected.clone());
                        return true;
                    }
                    false
                });
                client.publish(&entry.note);
            }
        }
        told.retain(|key| {
            let still = open.get(key).is_some_and(Entry::can_remirror);
            if !still {
                client.unpublish(*key);
            }
            still
        });
        drop(open);
    }

    /// Answers the request with the answer the person gave in the app. A request answered here
    /// first, or gone, takes nothing.
    fn answer(&self, answered: Answered) -> bool {
        let request = self
            .lock()
            .get(&answered.key)
            .filter(|entry| entry.can_remirror())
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

impl Entry {
    fn can_remirror(&self) -> bool {
        !self.delegated || self.delivery.borrow().can_remirror()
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
        let through = loop {
            let Some(current) = published.upgrade() else {
                return;
            };
            changes.borrow_and_update();
            if let Some((&key, _)) = current.lock().last_key_value() {
                break key;
            }
            drop(current);
            tokio::select! {
                () = stopped.cancelled() => return,
                changed = changes.changed() => if changed.is_err() { return },
            }
        };
        let client = tokio::select! {
            () = stopped.cancelled() => return,
            client = Client::connect(&instance) => client,
        };
        let Some(client) = client else {
            if let Some(current) = published.upgrade() {
                current.unavailable(through);
            }
            tokio::select! {
                () = stopped.cancelled() => return,
                () = tokio::time::sleep(RETRY) => {}
            }
            continue;
        };
        tracing::info!("the requests that wait for the person show in the app too");
        if !tell(&published, &client, &mut changes, &stopped).await {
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
    let disconnected = CancellationToken::new();
    let _disconnect = disconnected.clone().drop_guard();
    loop {
        let Some(current) = published.upgrade() else {
            return false;
        };
        changes.borrow_and_update();
        current.mirror(client, &mut told, &disconnected);
        drop(current);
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
