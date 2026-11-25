//! What the open thread holds, for its view to observe: the recorded transcript, the live turn,
//! the queue and where the thread works.
//!
//! Opening a thread reads its transcript from the runtime. A turn the app starts is followed
//! through its [`TurnHandle`], the turn's only reader: a task on the runtime's tokio runtime reads
//! the events and passes them to the store, which turns them into the live pieces of the turn.
//! When the turn ends, the store reads the transcript again and drops the live pieces.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{Context, Task};
use tokio::sync::{broadcast::error::RecvError, mpsc};
use trama_core::{QueuedMessage, ThreadId, TurnId};
use trama_runtime::{InstanceEvent, Prompt, RuntimeError, Sent, TurnEvent, TurnHandle, TurnRecord};

use crate::host::Host;
use crate::transcript::{Piece, pieces};

/// Where the thread works: the project and the branch of its checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    pub project: String,
    /// The checkout's branch; none outside git or on a detached head.
    pub branch: Option<String>,
}

/// The pieces of the turn under way, as its events bring them.
#[derive(Debug, Clone)]
struct Live {
    turn: TurnId,
    /// What the person sent, shown until the recorded turn holds it.
    prompt: Option<String>,
    pieces: Vec<Piece>,
    /// Where each block of the current response sits in `pieces`, by the block's index.
    blocks: HashMap<usize, usize>,
    /// Where the current response started in `pieces`, to drop it when the request is retried.
    response_start: usize,
}

impl Live {
    fn new(turn: TurnId, prompt: Option<String>) -> Self {
        Self {
            turn,
            prompt,
            pieces: Vec::new(),
            blocks: HashMap::new(),
            response_start: 0,
        }
    }

    fn apply(&mut self, event: TurnEvent) {
        match event {
            TurnEvent::Text { index, text } => self.grow(index, text, Piece::Text),
            TurnEvent::Thinking { index, text } => self.grow(index, text, Piece::Thinking),
            TurnEvent::ToolStarted { id, name, summary } => {
                let title = if summary.is_empty() {
                    name.clone()
                } else {
                    summary
                };
                self.pieces.push(Piece::Tool { id, name, title });
                self.next_response();
            }
            TurnEvent::Retrying { .. } => {
                self.pieces.truncate(self.response_start);
                self.blocks.clear();
            }
            TurnEvent::QueueRead { messages } => {
                self.pieces.extend(pieces(&messages));
                self.next_response();
            }
            _ => {}
        }
    }

    /// Adds the text to the block with the index, which starts as a new piece.
    fn grow(&mut self, index: usize, text: String, piece: fn(String) -> Piece) {
        if let Some(Piece::Text(grown) | Piece::Thinking(grown)) = self
            .blocks
            .get(&index)
            .and_then(|&at| self.pieces.get_mut(at))
        {
            grown.push_str(&text);
            return;
        }
        self.blocks.insert(index, self.pieces.len());
        self.pieces.push(piece(text));
    }

    fn next_response(&mut self) {
        self.blocks.clear();
        self.response_start = self.pieces.len();
    }
}

/// What the task that reads a turn passes to the store.
enum Forward {
    Event(Box<TurnEvent>),
    Ended,
}

/// The open thread.
pub struct ThreadStore {
    host: Arc<Host>,
    thread: ThreadId,
    recorded: Vec<TurnRecord>,
    queue: Vec<QueuedMessage>,
    place: Option<Place>,
    model: Option<String>,
    loaded: bool,
    live: Option<Live>,
    /// The cancel of the turn this store follows, while it runs.
    cancel: Option<mpsc::UnboundedSender<()>>,
    /// Which handle the store follows: a handle that send-now replaced is ignored.
    generation: u64,
    reloading: bool,
    reload_again: bool,
    /// The last failure to send or read, for the view to show.
    error: Option<String>,
    _events: Task<()>,
}

impl std::fmt::Debug for ThreadStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadStore")
            .field("thread", &self.thread)
            .field("turns", &self.recorded.len())
            .field("queue", &self.queue.len())
            .field("running", &self.is_running())
            .finish_non_exhaustive()
    }
}

impl ThreadStore {
    /// The store of the thread: it reads the transcript, the queue and the place now, and again
    /// whenever this runtime tells that the thread changed.
    pub fn new(host: Arc<Host>, thread: ThreadId, cx: &mut Context<Self>) -> Self {
        let events = Self::follow_instance(&host, thread, cx);
        let mut this = Self {
            host,
            thread,
            recorded: Vec::new(),
            queue: Vec::new(),
            place: None,
            model: None,
            loaded: false,
            live: None,
            cancel: None,
            generation: 0,
            reloading: false,
            reload_again: false,
            error: None,
            _events: events,
        };
        this.reload(cx);
        this.load_place(cx);
        this
    }

    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// Whether the first read of the transcript came back.
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether a turn this store started is running.
    pub const fn is_running(&self) -> bool {
        self.cancel.is_some()
    }

    pub const fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    /// The model of the thread's last turn.
    pub fn model(&self) -> Option<&str> {
        self.model.as_deref()
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The texts of the queue's messages, in the order the agent reads them.
    pub fn queue(&self) -> Vec<String> {
        self.queue
            .iter()
            .map(|queued| {
                queued
                    .content
                    .iter()
                    .filter_map(|block| match block {
                        trama_core::ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    }

    /// The pieces of every turn, the live one included.
    pub fn turns(&self) -> Vec<Vec<Piece>> {
        let mut turns: Vec<Vec<Piece>> = Vec::with_capacity(self.recorded.len() + 1);
        let mut live_shown = false;
        for record in &self.recorded {
            match &self.live {
                Some(live) if live.turn == record.turn.id => {
                    // The prompt is recorded; the rest comes from the events, ahead of the
                    // partial the runtime keeps saving.
                    let prompt = record
                        .messages
                        .iter()
                        .take_while(|message| message.role != trama_core::Role::Assistant)
                        .cloned()
                        .collect::<Vec<_>>();
                    let mut turn = pieces(&prompt);
                    turn.extend(live.pieces.iter().cloned());
                    turns.push(turn);
                    live_shown = true;
                }
                _ => turns.push(pieces(&record.messages)),
            }
        }
        if let Some(live) = self.live.as_ref().filter(|_| !live_shown) {
            let mut turn: Vec<Piece> = live.prompt.iter().cloned().map(Piece::User).collect();
            turn.extend(live.pieces.iter().cloned());
            turns.push(turn);
        }
        turns
    }

    /// Sends the text to the thread: it opens a turn, which the store follows, or enters the
    /// queue of the open turn.
    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let prompt = text.clone();
        let sent = self
            .host
            .spawn(async move { runtime.prompt_thread(thread, Prompt::text(text)).await });
        cx.spawn(async move |this, cx| {
            let sent = sent.await;
            this.update(cx, |this, cx| match flatten(sent) {
                Ok(Sent::Started(handle)) => this.follow(handle, Some(prompt), cx),
                Ok(Sent::Queued(queued)) => {
                    this.queue.push(queued);
                    cx.notify();
                }
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Sends the text now (D16): the open turn is cancelled, and a new one opens with the queue
    /// and the text.
    pub fn send_now(&mut self, text: String, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let prompt = text.clone();
        let started = self
            .host
            .spawn(async move { runtime.send_now(thread, Prompt::text(text)).await });
        cx.spawn(async move |this, cx| {
            let started = started.await;
            this.update(cx, |this, cx| match flatten(started) {
                Ok(handle) => this.follow(handle, Some(prompt), cx),
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Cancels the turn under way, if the store follows one.
    pub fn cancel(&self) {
        if let Some(cancel) = &self.cancel {
            let _ = cancel.send(());
        }
    }

    fn fail(&mut self, error: &str, cx: &mut Context<Self>) {
        tracing::warn!(thread = %self.thread, %error, "the thread could not take the message");
        self.error = Some(error.to_owned());
        cx.notify();
    }

    /// Follows the turn of the handle, in place of any the store followed before.
    fn follow(&mut self, handle: TurnHandle, prompt: Option<String>, cx: &mut Context<Self>) {
        self.generation += 1;
        let generation = self.generation;
        self.error = None;
        self.live = Some(Live::new(handle.turn(), prompt));
        let (cancel, cancelled) = mpsc::unbounded_channel();
        let (forward, mut forwarded) = mpsc::unbounded_channel();
        self.cancel = Some(cancel);
        drop(self.host.spawn(read_turn(handle, cancelled, forward)));
        cx.spawn(async move |this, cx| {
            while let Some(forwarded) = forwarded.recv().await {
                let ended = matches!(forwarded, Forward::Ended);
                let applied = this.update(cx, |this, cx| this.on_turn(generation, forwarded, cx));
                if ended || applied.is_err() {
                    break;
                }
            }
        })
        .detach();
        self.reload(cx);
        cx.notify();
    }

    fn on_turn(&mut self, generation: u64, forwarded: Forward, cx: &mut Context<Self>) {
        if generation != self.generation {
            return;
        }
        match forwarded {
            Forward::Event(event) => {
                let event = *event;
                let reread = matches!(
                    event,
                    TurnEvent::QueueRead { .. } | TurnEvent::NextTurn { .. }
                );
                if let TurnEvent::NextTurn { next, .. } = &event {
                    self.live = Some(Live::new(next.turn.id, None));
                } else if let Some(live) = &mut self.live {
                    live.apply(event);
                }
                if reread {
                    self.reload(cx);
                }
            }
            Forward::Ended => {
                self.cancel = None;
                self.reload(cx);
            }
        }
        cx.notify();
    }

    /// Reads the transcript and the queue again. A read already under way reads once more when it
    /// ends. With no turn followed, the live pieces give way to what was recorded.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reloading {
            self.reload_again = true;
            return;
        }
        self.reloading = true;
        let host = Arc::clone(&self.host);
        let thread = self.thread;
        cx.spawn(async move |this, cx| {
            loop {
                let runtime = host.runtime().clone();
                let read = host
                    .spawn(async move {
                        let transcript = runtime.transcript(thread).await?;
                        let queue = runtime.queue(thread).await?;
                        Ok::<_, RuntimeError>((transcript.turns, queue))
                    })
                    .await;
                let again = this.update(cx, |this, cx| {
                    match flatten(read) {
                        Ok((turns, queue)) => {
                            this.model = turns
                                .last()
                                .map(|record| record.turn.model.model_id.clone());
                            this.recorded = turns;
                            this.queue = queue;
                            this.loaded = true;
                            if this.cancel.is_none() {
                                this.live = None;
                            }
                        }
                        Err(error) => {
                            tracing::warn!(%thread, %error, "the thread could not be read");
                        }
                    }
                    cx.notify();
                    let again = std::mem::take(&mut this.reload_again);
                    this.reloading = again;
                    again
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn load_place(&self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self.host.spawn(async move {
            let checkout = runtime.thread_checkout(thread).await?;
            let project = runtime
                .workspaces()
                .await?
                .into_iter()
                .find(|workspace| workspace.id == checkout.workspace_id)
                .map(|workspace| workspace.name);
            let project = project.unwrap_or_else(|| folder_name(&checkout.root));
            Ok::<_, RuntimeError>(Place {
                project,
                branch: branch(&checkout.root),
            })
        });
        cx.spawn(async move |this, cx| {
            let place = read.await;
            this.update(cx, |this, cx| match flatten(place) {
                Ok(place) => {
                    this.place = Some(place);
                    cx.notify();
                }
                Err(error) => {
                    tracing::warn!(%thread, %error, "the thread's checkout could not be read");
                }
            })
            .ok();
        })
        .detach();
    }

    /// Reads the thread again when this runtime tells it changed, such as a turn another view
    /// started; a reader that fell behind reads it again too.
    fn follow_instance(host: &Host, thread: ThreadId, cx: &Context<Self>) -> Task<()> {
        let mut events = host.runtime().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                let mine = match events.recv().await {
                    Ok(event) => concerns(&event, thread),
                    Err(RecvError::Lagged(_)) => true,
                    Err(RecvError::Closed) => break,
                };
                if mine && this.update(cx, Self::reload).is_err() {
                    break;
                }
            }
        })
    }
}

fn concerns(event: &InstanceEvent, thread: ThreadId) -> bool {
    match event {
        InstanceEvent::ThreadChanged { thread: changed }
        | InstanceEvent::TurnStarted {
            thread: changed, ..
        }
        | InstanceEvent::TurnEnded {
            thread: changed, ..
        } => *changed == thread,
        _ => false,
    }
}

/// Reads the turn's events and passes them on, and cancels the turn when asked, until it ends.
async fn read_turn(
    mut handle: TurnHandle,
    mut cancelled: mpsc::UnboundedReceiver<()>,
    forward: mpsc::UnboundedSender<Forward>,
) {
    let mut can_cancel = true;
    loop {
        tokio::select! {
            asked = cancelled.recv(), if can_cancel => match asked {
                Some(()) => handle.cancel(),
                None => can_cancel = false,
            },
            event = handle.next_event() => match event {
                Some(event) => {
                    let _ = forward.send(Forward::Event(Box::new(event)));
                }
                None => break,
            },
        }
    }
    if let Err(error) = handle.outcome().await {
        tracing::warn!(%error, "the turn ended with an error");
    }
    let _ = forward.send(Forward::Ended);
}

/// The result of runtime work started from GPUI, with the task's failure as an error too.
fn flatten<T>(
    result: Result<Result<T, RuntimeError>, tokio::task::JoinError>,
) -> Result<T, String> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
}

fn folder_name(root: &Path) -> String {
    root.file_name().map_or_else(
        || root.display().to_string(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The branch the checkout is on, as git tells it.
fn branch(root: &Path) -> Option<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["symbolic-ref", "--short", "-q", "HEAD"])
        .output()
        .ok()?;
    let branch = String::from_utf8(output.stdout).ok()?.trim().to_owned();
    (output.status.success() && !branch.is_empty()).then_some(branch)
}
