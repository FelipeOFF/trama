//! The CLI's side of the socket: it asks the open app for threads and turns, and follows each
//! turn the app runs for it through a [`TurnHandle`], as if this process ran it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedReadHalf;
use tokio::sync::{mpsc, oneshot};
use trama_core::{ThreadId, Turn, TurnId};
use trama_llm::CancellationToken;
use trama_remote_protocol::{Error, JSONRPC, Request, Response};

use super::Remote;
use super::wire::{
    self, Answer, AnswerResult, Answered, Cancel, ClosedNote, EndedNote, ErrorKind, EventNote,
    Initialize, Last, PublishedNote, Send, SentWire, Start, Started, ThreadStarted,
    UnpublishedNote, WireError, WireEvent, WorkspaceNotes, method,
};
use crate::{Instance, Prompt, RuntimeError, Sent, TurnCancellation, TurnHandle, TurnOutcome};

/// How long the app has to answer the `initialize` before the client gives up on it and the CLI
/// runs alone: an app that hangs does not hang the CLI.
const HANDSHAKE: Duration = Duration::from_secs(5);

/// A connection to the open app of the instance.
#[derive(Debug)]
pub struct Client {
    out: mpsc::UnboundedSender<String>,
    state: Arc<Mutex<State>>,
    ids: AtomicU64,
    /// Where the prompts the client rebuilds send their answers.
    answers: mpsc::UnboundedSender<(u64, Answer)>,
}

#[derive(Debug, Default)]
struct State {
    closed: bool,
    /// The requests that wait for their response, by id.
    calls: HashMap<u64, oneshot::Sender<Result<Value, Error>>>,
    /// What came for each handle, by its first turn, until its reader takes it.
    handles: HashMap<TurnId, Slot>,
    /// Where the app's answers to the requests this process published go (#138).
    published: Option<mpsc::UnboundedSender<Answered>>,
}

#[derive(Debug)]
struct Slot {
    sender: Option<mpsc::UnboundedSender<Item>>,
    receiver: Option<mpsc::UnboundedReceiver<Item>>,
}

/// What the app tells about a handle.
#[derive(Debug)]
enum Item {
    Event(Box<WireEvent>),
    Closed(u64),
    Ended(Box<Result<Turn, WireError>>),
}

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

impl State {
    /// The handle's slot, made when the first of its notifications or its reader comes.
    fn slot(&mut self, handle: TurnId) -> &mut Slot {
        self.handles.entry(handle).or_insert_with(|| {
            let (sender, receiver) = mpsc::unbounded_channel();
            Slot {
                sender: Some(sender),
                receiver: Some(receiver),
            }
        })
    }

    fn take(&mut self, handle: TurnId) -> Option<mpsc::UnboundedReceiver<Item>> {
        if self.closed {
            return self.handles.remove(&handle)?.receiver;
        }
        self.slot(handle).receiver.take()
    }

    fn deliver(&mut self, handle: TurnId, item: Item) {
        if let Some(sender) = &self.slot(handle).sender {
            let _ = sender.send(item);
        }
    }

    fn close(&mut self) {
        self.closed = true;
        self.calls.clear();
        self.published = None;
        for slot in self.handles.values_mut() {
            // A response may have reached its caller before it took the buffered events.
            slot.sender.take();
        }
    }
}

/// The error of a client whose app went away.
fn gone() -> RuntimeError {
    RuntimeError::App {
        message: "the Trama app closed the connection before the end".to_owned(),
        kind: ErrorKind::Failed,
    }
}

impl Client {
    /// Connects to the open app of the instance. `None` when no app answers, as when none is open,
    /// the socket was left by an app that died, or the app does not answer in time.
    pub async fn connect(instance: &Instance) -> Option<Self> {
        let stream = match UnixStream::connect(instance.socket()).await {
            Ok(stream) => stream,
            Err(error) => {
                tracing::debug!(%error, "no app answers on the socket");
                return None;
            }
        };
        let client = Self::over(stream);
        let asked = Initialize {
            version: wire::VERSION,
        };
        match tokio::time::timeout(
            HANDSHAKE,
            client.call::<_, Initialize>(method::INITIALIZE, &asked),
        )
        .await
        {
            Ok(Ok(answer)) if answer.version == wire::VERSION => Some(client),
            Ok(Ok(answer)) => {
                tracing::info!(version = answer.version, "the app speaks another version");
                None
            }
            Ok(Err(error)) => {
                tracing::info!(%error, "the app refused the session");
                None
            }
            Err(_) => {
                tracing::info!("the app did not answer the socket in time");
                None
            }
        }
    }

    fn over(stream: UnixStream) -> Self {
        let (read, mut write) = stream.into_split();
        let (out, mut lines) = mpsc::unbounded_channel::<String>();
        let closed = CancellationToken::new();
        let close_reader = closed.clone().drop_guard();
        tokio::spawn(async move {
            // When the client gives up on an unresponsive app, the writer's last sender
            // goes away. The reader must release its half even if the app never sends EOF.
            let _close_reader = close_reader;
            while let Some(mut line) = lines.recv().await {
                line.push('\n');
                if write.write_all(line.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let state = Arc::new(Mutex::new(State::default()));
        let reading = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::select! {
                () = closed.cancelled() => {},
                () = read_lines(&reading, read) => {},
            }
            lock(&reading).close();
        });
        let (answers, mut answered) = mpsc::unbounded_channel::<(u64, Answer)>();
        let to_app = out.clone();
        tokio::spawn(async move {
            while let Some((key, answer)) = answered.recv().await {
                notify(&to_app, method::REQUEST_ANSWER, &Answered { key, answer });
            }
        });
        Self {
            out,
            state,
            ids: AtomicU64::new(0),
            answers,
        }
    }

    /// Opens the directory as a workspace in the app and starts a thread in it, as
    /// [`crate::Runtime::start_thread`] does, on the root of a virtual workspace unless
    /// `only_here`.
    pub async fn start_thread(
        &self,
        dir: PathBuf,
        only_here: bool,
        prompt: Prompt,
    ) -> Result<(TurnHandle, WorkspaceNotes), RuntimeError> {
        let start = Start {
            dir,
            only_here,
            prompt,
        };
        let started: ThreadStarted = self.call(method::THREAD_START, &start).await?;
        Ok((self.handle(started.started), started.workspace))
    }

    /// The last thread of the directory's checkout, as the CLI's `--continue` finds it.
    pub async fn last_thread(
        &self,
        dir: PathBuf,
        only_here: bool,
    ) -> Result<Option<ThreadId>, RuntimeError> {
        self.call(method::THREAD_LAST, &Last { dir, only_here })
            .await
    }

    /// Waits for the app to finish the title request for this thread.
    pub async fn wait_title(&self, thread: ThreadId) {
        if let Err(error) = self
            .call::<_, ()>(method::THREAD_WAIT_TITLE, &[thread])
            .await
        {
            tracing::debug!(%error, "could not wait for the app's title request");
        }
    }

    /// Runs a thread command in the app without opening a local runtime.
    pub async fn thread_operation(
        &self,
        operation: wire::ThreadOperation,
    ) -> Result<wire::ThreadOperationResult, RuntimeError> {
        self.call(method::THREAD_OPERATION, &operation).await
    }

    /// Sends the prompt to the thread, as [`crate::Runtime::prompt_thread`] does.
    pub async fn prompt_thread(
        &self,
        thread: ThreadId,
        prompt: Prompt,
    ) -> Result<Sent, RuntimeError> {
        let send = Send {
            thread,
            prompt,
            now: false,
        };
        Ok(match self.call(method::THREAD_PROMPT, &send).await? {
            SentWire::Started(started) => Sent::Started(self.handle(started)),
            SentWire::Queued(queued) => Sent::Queued(queued),
        })
    }

    /// Sends the prompt to the thread now, as [`crate::Runtime::send_now`] does.
    pub async fn send_now(
        &self,
        thread: ThreadId,
        prompt: Prompt,
    ) -> Result<TurnHandle, RuntimeError> {
        let send = Send {
            thread,
            prompt,
            now: true,
        };
        match self.call(method::THREAD_PROMPT, &send).await? {
            SentWire::Started(started) => Ok(self.handle(started)),
            SentWire::Queued(_) => Err(RuntimeError::App {
                message: "the app queued a message it was asked to send now".to_owned(),
                kind: ErrorKind::Failed,
            }),
        }
    }

    /// The app's answers to the requests this process publishes, until the connection ends
    /// (#138).
    pub(crate) fn published_answers(&self) -> mpsc::UnboundedReceiver<Answered> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut state = lock(&self.state);
        if !state.closed {
            state.published = Some(sender);
        }
        receiver
    }

    /// Tells the app a request that waits for the person here.
    pub(crate) fn publish(&self, note: &PublishedNote) {
        notify(&self.out, method::REQUEST_PUBLISH, note);
    }

    /// Tells the app that a request it was told no longer waits.
    pub(crate) fn unpublish(&self, key: u64) {
        notify(
            &self.out,
            method::REQUEST_UNPUBLISH,
            &UnpublishedNote { key },
        );
    }

    pub(crate) fn published_result(&self, result: &AnswerResult) {
        notify(&self.out, method::PUBLISHED_ANSWER_RESULT, result);
    }

    /// The handle of a turn the app started for the client: its events come from the app, and
    /// cancelling it asks the app to cancel.
    fn handle(&self, started: Started) -> TurnHandle {
        let items = lock(&self.state)
            .take(started.turn)
            .unwrap_or_else(|| mpsc::unbounded_channel().1);
        let cancellation = TurnCancellation::new(started.turn);
        let (events, reader) = mpsc::unbounded_channel();
        let pump = Pump {
            handle: started.turn,
            items,
            events,
            cancellation: cancellation.clone(),
            out: self.out.clone(),
            answers: self.answers.clone(),
        };
        let state = Arc::clone(&self.state);
        let turn = started.turn;
        TurnHandle::new(
            started.thread,
            started.turn,
            reader,
            cancellation,
            tokio::spawn(async move {
                let outcome = pump.run().await;
                lock(&state).handles.remove(&turn);
                outcome
            }),
        )
    }

    async fn call<P: Serialize + Sync, R: DeserializeOwned>(
        &self,
        method: &str,
        params: &P,
    ) -> Result<R, RuntimeError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (answer, answered) = oneshot::channel();
        let request = Request {
            jsonrpc: JSONRPC.to_owned(),
            id: Some(id.into()),
            method: method.to_owned(),
            params: Some(serde_json::to_value(params).map_err(invalid)?),
        };
        let line = serde_json::to_string(&request).map_err(invalid)?;
        {
            let mut state = lock(&self.state);
            if state.closed {
                return Err(gone());
            }
            self.out.send(line).map_err(|_| gone())?;
            state.calls.insert(id, answer);
        }
        match answered.await {
            Ok(Ok(result)) => serde_json::from_value(result).map_err(invalid),
            Ok(Err(error)) => Err(RuntimeError::App {
                kind: wire::code::kind(error.code).unwrap_or(ErrorKind::Failed),
                message: error.message,
            }),
            Err(_) => Err(gone()),
        }
    }
}

fn invalid(error: serde_json::Error) -> RuntimeError {
    RuntimeError::App {
        message: format!("the app's socket sent what the CLI does not read: {error}"),
        kind: ErrorKind::Failed,
    }
}

/// Reads what the app sends, until it closes the connection: then every call and handle that
/// waits hears that the app is gone.
async fn read_lines(state: &Mutex<State>, read: OwnedReadHalf) {
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            tracing::warn!("the app sent a line that is not JSON");
            continue;
        };
        if value.get("method").is_some() {
            heard(&mut lock(state), value);
        } else if let Ok(response) = serde_json::from_value::<Response>(value) {
            let call = response
                .id
                .as_u64()
                .and_then(|id| lock(state).calls.remove(&id));
            if let Some(call) = call {
                let result = match response.error {
                    Some(error) => Err(error),
                    None => Ok(response.result.unwrap_or(Value::Null)),
                };
                let _ = call.send(result);
            }
        }
    }
}

/// A notification of the app, about one of the client's handles.
fn heard(state: &mut State, value: Value) {
    let Ok(note) = serde_json::from_value::<Request>(value) else {
        return;
    };
    let params = note.params.unwrap_or(Value::Null);
    match note.method.as_str() {
        method::TURN_EVENT => match serde_json::from_value::<EventNote>(params) {
            Ok(note) => state.deliver(note.handle, Item::Event(Box::new(note.event))),
            Err(error) => tracing::warn!(%error, "the app sent an event the CLI does not read"),
        },
        method::TURN_ENDED => match serde_json::from_value::<EndedNote>(params) {
            Ok(note) => state.deliver(note.handle, Item::Ended(Box::new(note.outcome))),
            Err(error) => tracing::warn!(%error, "the app sent an end the CLI does not read"),
        },
        method::PUBLISHED_ANSWER => match serde_json::from_value::<Answered>(params) {
            Ok(answered) => {
                if let Some(published) = &state.published {
                    let _ = published.send(answered);
                }
            }
            Err(error) => tracing::warn!(%error, "the app sent an answer the CLI does not read"),
        },
        method::REQUEST_CLOSED => match serde_json::from_value::<ClosedNote>(params) {
            Ok(note) => state.deliver(note.handle, Item::Closed(note.key)),
            Err(error) => {
                tracing::warn!(%error, "the app sent a request close the CLI does not read");
            }
        },
        other => tracing::debug!(
            method = other,
            "the app sent a notification the CLI ignores"
        ),
    }
}

/// Passes a handle's events from the app to its reader, and its cancels to the app.
struct Pump {
    handle: TurnId,
    items: mpsc::UnboundedReceiver<Item>,
    events: mpsc::UnboundedSender<crate::TurnEvent>,
    cancellation: TurnCancellation,
    out: mpsc::UnboundedSender<String>,
    answers: mpsc::UnboundedSender<(u64, Answer)>,
}

impl Pump {
    async fn run(mut self) -> Result<TurnOutcome, RuntimeError> {
        let mut current = self.handle;
        let mut token = self.cancellation.current();
        let mut asked = false;
        let closed = CancellationToken::new();
        let _closing = closed.clone().drop_guard();
        let mut pending = HashMap::new();
        loop {
            let cancelled = token.clone();
            tokio::select! {
                biased;
                item = self.items.recv() => match item {
                    Some(Item::Event(event)) => {
                        // The handle goes on with the turn the queue opened, and so do its cancels.
                        if let WireEvent::NextTurn { next, .. } = event.as_ref() {
                            current = next.turn.id;
                            token = self.cancellation.renew(current);
                            asked = false;
                        }
                        let _ = self.events.send(event.into_event(|key| {
                            let token = closed.child_token();
                            pending.insert(key, token.clone());
                            Remote::new(key, self.answers.clone(), token)
                        }));
                    }
                    Some(Item::Closed(key)) => {
                        if let Some(token) = pending.remove(&key) {
                            token.cancel();
                        }
                    }
                    Some(Item::Ended(outcome)) => {
                        return (*outcome)
                            .map(|turn| TurnOutcome { turn })
                            .map_err(RuntimeError::from);
                    }
                    None => return Err(gone()),
                },
                () = cancelled.cancelled(), if !asked => {
                    asked = true;
                    notify(&self.out, method::TURN_CANCEL, &Cancel { handle: self.handle, turn: current });
                }
            }
        }
    }
}

fn notify(out: &mpsc::UnboundedSender<String>, method: &str, params: &impl Serialize) {
    let Ok(params) = serde_json::to_value(params) else {
        return;
    };
    let request = Request {
        jsonrpc: JSONRPC.to_owned(),
        id: None,
        method: method.to_owned(),
        params: Some(params),
    };
    if let Ok(line) = serde_json::to_string(&request) {
        let _ = out.send(line);
    }
}

#[cfg(test)]
#[path = "client_tests.rs"]
mod tests;
