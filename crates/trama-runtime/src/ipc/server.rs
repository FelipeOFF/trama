//! The app's side of the socket: it owns the endpoint, runs the clients' turns in its runtime and
//! shares them with its own views.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use trama_core::{ThreadId, TurnId};
use trama_remote_protocol::{Error, JSONRPC, Request, Response, code as rpc};

use super::wire::{
    self, Answered, Cancel, EndedNote, EventNote, Initialize, Last, Send, SentWire, Start, Started,
    ThreadStarted, WireError, WireEvent, WorkspaceNotes, method,
};
use crate::instance_events::InstanceEvent;
use crate::{PersonRequest, Runtime, RuntimeError, Sent, TurnCancellation, TurnEvent, TurnHandle};

/// How long the accept loop rests after a failed accept, such as one with no file descriptors
/// left, before it tries again.
const ACCEPT_REST: Duration = Duration::from_millis(100);

/// The owner of the instance's socket, while it lives. Dropping it closes the endpoint: the
/// socket's file goes away, and the lock is released.
#[derive(Debug)]
pub struct Server {
    shared: Arc<Shared>,
    accept: JoinHandle<()>,
    path: PathBuf,
    _lock: File,
}

#[derive(Debug)]
struct Shared {
    runtime: Runtime,
    /// The turns the server runs for its clients, by thread, for the app's views to follow.
    feeds: Mutex<HashMap<ThreadId, Feed>>,
}

/// A turn the server runs for a client, and the events it had so far.
#[derive(Debug)]
struct Feed {
    /// The first turn of the handle.
    handle: TurnId,
    cancellation: TurnCancellation,
    history: Vec<TurnEvent>,
    watchers: Vec<mpsc::UnboundedSender<TurnEvent>>,
}

/// A turn the server runs for a client, as a view of the app follows it: every event from the
/// first, then each one as it comes, until the turn and the ones the queue opens after it end.
#[derive(Debug)]
#[non_exhaustive]
pub struct Watch {
    /// The first turn of the events.
    pub turn: TurnId,
    /// Cancels the turn under way.
    pub cancellation: TurnCancellation,
    pub events: mpsc::UnboundedReceiver<TurnEvent>,
}

impl Server {
    /// Takes the instance's socket and serves it with the runtime, which should keep the requests
    /// open ([`crate::Options::with_open_requests`]), so they stay answerable in the app after a
    /// client leaves. `None` when another process owns the socket. A socket left by an owner
    /// that died is replaced. Runs inside a tokio runtime.
    pub fn start(runtime: Runtime) -> io::Result<Option<Self>> {
        let instance = runtime.instance().clone();
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(instance.socket_lock())?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(fs::TryLockError::WouldBlock) => {
                tracing::info!("another process owns the app's socket");
                return Ok(None);
            }
            Err(fs::TryLockError::Error(error)) => return Err(error),
        }
        let path = instance.socket();
        match fs::remove_file(&path) {
            Ok(()) => tracing::info!(path = %path.display(), "removed the socket of a gone owner"),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        let listener = UnixListener::bind(&path)?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        let shared = Arc::new(Shared {
            runtime,
            feeds: Mutex::new(HashMap::new()),
        });
        let accept = tokio::spawn(accept(Arc::clone(&shared), listener));
        Ok(Some(Self {
            shared,
            accept,
            path,
            _lock: lock,
        }))
    }

    /// The socket's file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Follows the turn the server runs for a client in the thread, if it runs one.
    pub fn watch(&self, thread: ThreadId) -> Option<Watch> {
        let mut feeds = self.shared.feeds();
        let feed = feeds.get_mut(&thread)?;
        let (watcher, events) = mpsc::unbounded_channel();
        for event in &feed.history {
            let _ = watcher.send(event.clone());
        }
        feed.watchers.push(watcher);
        let watch = Watch {
            turn: feed.handle,
            cancellation: feed.cancellation.clone(),
            events,
        };
        drop(feeds);
        Some(watch)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.accept.abort();
        if let Err(error) = fs::remove_file(&self.path) {
            tracing::warn!(%error, "the app's socket could not be removed");
        }
    }
}

impl Shared {
    fn feeds(&self) -> MutexGuard<'_, HashMap<ThreadId, Feed>> {
        self.feeds.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts sharing the turn of the handle, and tells the views that the thread changed.
    fn open(&self, thread: ThreadId, handle: TurnId, cancellation: TurnCancellation) {
        self.feeds().insert(
            thread,
            Feed {
                handle,
                cancellation,
                history: Vec::new(),
                watchers: Vec::new(),
            },
        );
        self.runtime
            .inner
            .events
            .send(InstanceEvent::ThreadChanged { thread });
    }

    fn publish(&self, thread: ThreadId, handle: TurnId, event: &TurnEvent) {
        let mut feeds = self.feeds();
        let Some(feed) = feeds.get_mut(&thread).filter(|feed| feed.handle == handle) else {
            return;
        };
        feed.history.push(event.clone());
        feed.watchers
            .retain(|watcher| watcher.send(event.clone()).is_ok());
        drop(feeds);
    }

    /// The handle ended: its watchers hear the end.
    fn close(&self, thread: ThreadId, handle: TurnId) {
        let mut feeds = self.feeds();
        if feeds.get(&thread).is_some_and(|feed| feed.handle == handle) {
            feeds.remove(&thread);
        }
    }
}

async fn accept(shared: Arc<Shared>, listener: UnixListener) {
    loop {
        match listener.accept().await {
            Ok((stream, _)) => {
                tokio::spawn(serve(Arc::clone(&shared), stream));
            }
            Err(error) => {
                tracing::warn!(%error, "the app's socket could not accept a connection");
                tokio::time::sleep(ACCEPT_REST).await;
            }
        }
    }
}

/// Serves a client until it closes the connection. Its turns go on in the app.
async fn serve(shared: Arc<Shared>, stream: UnixStream) {
    let (read, mut write) = stream.into_split();
    let (out, mut lines_out) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(mut line) = lines_out.recv().await {
            line.push('\n');
            if write.write_all(line.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    let mut connection = Connection {
        shared,
        out,
        initialized: false,
        kept: Arc::default(),
        keys: Arc::default(),
        handles: Arc::default(),
    };
    let mut lines = BufReader::new(read).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        connection.handle(&line).await;
    }
}

/// A request the server sent to a client, under its key, until the client answers it or the turn
/// ends.
#[derive(Debug)]
struct Kept {
    handle: TurnId,
    request: PersonRequest,
}

type Locked<T> = Arc<Mutex<T>>;

fn lock<T>(value: &Mutex<T>) -> MutexGuard<'_, T> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Connection {
    shared: Arc<Shared>,
    out: mpsc::UnboundedSender<String>,
    initialized: bool,
    kept: Locked<HashMap<u64, Kept>>,
    keys: Arc<AtomicU64>,
    /// The cancellation of each handle the connection started, by its first turn.
    handles: Locked<HashMap<TurnId, TurnCancellation>>,
}

/// What a method gives back: the result and, for one that started a turn, its handle, which the
/// connection follows after the response.
type Called = Result<(Value, Option<TurnHandle>), Error>;

impl Connection {
    async fn handle(&mut self, line: &str) {
        let request: Request = match serde_json::from_str(line) {
            Ok(request) => request,
            Err(error) => {
                let error = Error::new(
                    rpc::PARSE_ERROR,
                    format!("the line is not a request: {error}"),
                );
                send(&self.out, &Response::error(Value::Null, error));
                return;
            }
        };
        let params = request.params.unwrap_or(Value::Null);
        let called = self.call(&request.method, params).await;
        // A notification gets no response; a turn it started is followed all the same.
        let (response, handle) = match (called, request.id) {
            (Ok((result, handle)), id) => (id.map(|id| Response::result(id, result)), handle),
            (Err(error), Some(id)) => (Some(Response::error(id, error)), None),
            (Err(error), None) => {
                tracing::info!(
                    method = request.method,
                    error = error.message,
                    "a notification failed"
                );
                (None, None)
            }
        };
        if let Some(response) = response {
            send(&self.out, &response);
        }
        if let Some(handle) = handle {
            self.follow(handle);
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Called {
        if method == method::INITIALIZE {
            return self.initialize(params);
        }
        if !self.initialized {
            return Err(Error::new(rpc::NOT_INITIALIZED, "initialize first"));
        }
        let runtime = self.shared.runtime.clone();
        match method {
            method::THREAD_START => thread_start(&runtime, parse(params)?).await,
            method::THREAD_LAST => thread_last(&runtime, parse(params)?).await,
            method::THREAD_PROMPT => thread_prompt(&runtime, parse(params)?).await,
            method::TURN_CANCEL => {
                self.cancel(&parse(params)?);
                plain(&Value::Null)
            }
            method::REQUEST_ANSWER => {
                self.answer(parse(params)?);
                plain(&Value::Null)
            }
            other => Err(Error::new(
                rpc::METHOD_NOT_FOUND,
                format!("the app's socket has no method `{other}`"),
            )),
        }
    }

    fn initialize(&mut self, params: Value) -> Called {
        let asked: Initialize = parse(params)?;
        if asked.version != wire::VERSION {
            return Err(Error::new(
                wire::code::PROTOCOL_MISMATCH,
                format!(
                    "the app speaks version {} of the socket, not {}",
                    wire::VERSION,
                    asked.version
                ),
            ));
        }
        self.initialized = true;
        plain(&Initialize {
            version: wire::VERSION,
        })
    }

    fn cancel(&self, cancel: &Cancel) {
        if let Some(cancellation) = lock(&self.handles).get(&cancel.handle) {
            cancellation.cancel_turn(cancel.turn);
        }
    }

    /// Answers the kept request. An answer the request does not take, such as an option it does
    /// not offer, leaves it open.
    fn answer(&self, answered: Answered) {
        let kept = lock(&self.kept).remove(&answered.key);
        if let Some(kept) = kept
            && !wire::answer(&kept.request, answered.answer)
            && kept.request.is_pending()
        {
            lock(&self.kept).insert(answered.key, kept);
        }
    }

    /// Sends the client the events of the handle and how it ended, and shares them with the app's
    /// views.
    fn follow(&self, mut handle: TurnHandle) {
        let thread = handle.thread();
        let first = handle.turn();
        let cancellation = handle.cancellation();
        lock(&self.handles).insert(first, cancellation.clone());
        self.shared.open(thread, first, cancellation);
        let shared = Arc::clone(&self.shared);
        let out = self.out.clone();
        let kept = Arc::clone(&self.kept);
        let keys = Arc::clone(&self.keys);
        let handles = Arc::clone(&self.handles);
        tokio::spawn(async move {
            while let Some(event) = handle.next_event().await {
                shared.publish(thread, first, &event);
                let event = WireEvent::of(
                    event,
                    || keys.fetch_add(1, Ordering::Relaxed),
                    |key, request| {
                        lock(&kept).insert(
                            key,
                            Kept {
                                handle: first,
                                request,
                            },
                        );
                    },
                );
                notify(
                    &out,
                    method::TURN_EVENT,
                    &EventNote {
                        handle: first,
                        event,
                    },
                );
            }
            let outcome = handle
                .outcome()
                .await
                .map(|outcome| outcome.turn)
                .map_err(|error| WireError::from(&error));
            shared.close(thread, first);
            lock(&kept).retain(|_, kept| kept.handle != first);
            lock(&handles).remove(&first);
            notify(
                &out,
                method::TURN_ENDED,
                &EndedNote {
                    handle: first,
                    outcome,
                },
            );
        });
    }
}

async fn thread_start(runtime: &Runtime, start: Start) -> Called {
    let (handle, workspace) = runtime
        .start_thread_in(start.dir, start.only_here, start.prompt)
        .await
        .map_err(failure)?;
    let started = Started {
        thread: handle.thread(),
        turn: handle.turn(),
    };
    Ok((
        to_value(&ThreadStarted { started, workspace })?,
        Some(handle),
    ))
}

async fn thread_last(runtime: &Runtime, last: Last) -> Called {
    let thread = runtime
        .last_thread_in(&last.dir, last.only_here)
        .await
        .map_err(failure)?;
    plain(&thread)
}

async fn thread_prompt(runtime: &Runtime, sent: Send) -> Called {
    let sent = if sent.now {
        runtime
            .send_now(sent.thread, sent.prompt)
            .await
            .map(Sent::Started)
    } else {
        runtime.prompt_thread(sent.thread, sent.prompt).await
    };
    match sent.map_err(failure)? {
        Sent::Started(handle) => {
            let result = SentWire::Started(Started {
                thread: handle.thread(),
                turn: handle.turn(),
            });
            Ok((to_value(&result)?, Some(handle)))
        }
        Sent::Queued(queued) => plain(&SentWire::Queued(queued)),
    }
}

impl Runtime {
    /// Opens the directory as a workspace and starts a thread in it, as the CLI's `trama run`
    /// does: in a member of a virtual workspace, on its root with the member as the primary
    /// checkout, unless `only_here`.
    pub async fn start_thread_in(
        &self,
        dir: PathBuf,
        only_here: bool,
        prompt: crate::Prompt,
    ) -> Result<(TurnHandle, WorkspaceNotes), RuntimeError> {
        let opened = self.open_workspace(dir).await?;
        let notes = WorkspaceNotes::from(&opened);
        let member = opened.opened.checkout.id;
        let handle = match opened.virtual_root.filter(|_| !only_here) {
            Some(root) => {
                self.start_thread_with_primary(root, Some(member), prompt)
                    .await?
            }
            None => self.start_thread(member, prompt).await?,
        };
        Ok((handle, notes))
    }

    /// The last thread of the directory's checkout, as the CLI's `--continue` finds it, without
    /// opening a workspace; in a member of a virtual workspace, its root's, unless `only_here`.
    pub async fn last_thread_in(
        &self,
        dir: &Path,
        only_here: bool,
    ) -> Result<Option<ThreadId>, RuntimeError> {
        let Some(opened) = self.existing_workspace(dir).await? else {
            return Ok(None);
        };
        let checkout = match self.virtual_root(&opened).await? {
            Some(root) if !only_here => root,
            _ => opened.checkout,
        };
        Ok(self.last_thread(&checkout).await?.map(|thread| thread.id))
    }
}

fn plain(value: &impl Serialize) -> Called {
    Ok((to_value(value)?, None))
}

fn to_value(value: &impl Serialize) -> Result<Value, Error> {
    serde_json::to_value(value).map_err(|error| Error::new(rpc::INTERNAL_ERROR, error.to_string()))
}

fn parse<T: DeserializeOwned>(params: Value) -> Result<T, Error> {
    serde_json::from_value(params)
        .map_err(|error| Error::new(rpc::INVALID_PARAMS, format!("invalid params: {error}")))
}

/// The runtime's error as the client gets it: the code says its kind.
fn failure(error: RuntimeError) -> Error {
    let error = WireError::from(&error);
    Error::new(wire::code::of(error.kind), error.message)
}

fn send(out: &mpsc::UnboundedSender<String>, message: &impl Serialize) {
    match serde_json::to_string(message) {
        Ok(line) => {
            // A client that left gets nothing.
            let _ = out.send(line);
        }
        Err(error) => tracing::warn!(%error, "a message of the app's socket could not be written"),
    }
}

fn notify(out: &mpsc::UnboundedSender<String>, method: &str, params: &impl Serialize) {
    match serde_json::to_value(params) {
        Ok(params) => send(
            out,
            &Request {
                jsonrpc: JSONRPC.to_owned(),
                id: None,
                method: method.to_owned(),
                params: Some(params),
            },
        ),
        Err(error) => {
            tracing::warn!(%error, method, "a notification of the app's socket could not be written");
        }
    }
}
