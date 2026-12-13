//! What the open thread holds, for its view to observe: the recorded transcript, the live turn,
//! the queue and where the thread works.
//!
//! Opening a thread reads its transcript from the runtime. A turn the app starts is followed
//! through its [`TurnHandle`], the turn's only reader: a task on the runtime's tokio runtime reads
//! the events and passes them to the store, which turns them into the live pieces of the turn.
//! When the turn ends, the store reads the transcript again and drops the live pieces.
//!
//! A turn the app runs for the CLI, through the instance's socket (#139), is followed the same
//! way, through the socket's [`Watch`] of the thread: from its first event, as it comes.
//! A turn the runtime opened by itself for the agent's background commands that ended (#175) is
//! followed through the handle the runtime keeps for it, [`trama_runtime::Runtime::take_woken_turn`].

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, Task};
use language::{Buffer, Capability};
use serde_json::{Map, Value};
use tokio::sync::{broadcast::error::RecvError, mpsc};
use trama_core::external::{ConfigOption, ConfigValue};
use trama_core::{
    Attachment, CommentGroup, CommentThread, Comments, ContentBlock, Highlight, HighlightId,
    ImageBlock, MessageId, QueuedMessage, Role, ThreadId, Timestamp, TurnId, TurnState, external,
};
use trama_runtime::ipc::{AnswerReceipt, Watch};
use trama_runtime::{
    AgentOptionValue, ContextUsage, DbError, ElicitationAnswer, ElicitationMode, InstanceEvent,
    ModelCatalog, ModelEfforts, ModelSpec, NewHighlight, OpenRequest, PermissionAnswer,
    PersonRequest, Prompt, RuntimeError, Sent, TurnCancellation, TurnEvent, TurnHandle, TurnRecord,
};

use crate::attention::web_page;
use crate::composer;
use crate::host::Host;
use crate::mention_picker::{SkillChoice, ThreadChoice};
use crate::terminal::ThreadTerminals;
use crate::transcript::{
    Piece, SubagentCard, SubagentKey, SubagentState, card_state, content_pieces, pieces,
    recorded_pieces, with_durations,
};

#[path = "thread_store_comment_draft.rs"]
mod comment_draft;
#[path = "thread_store_default_model.rs"]
mod default_model;
#[path = "thread_store_land.rs"]
mod land;
pub use land::MergeSkills;
#[path = "thread_store_rail.rs"]
mod rail;
pub use rail::MessageDetails;
#[path = "thread_store_work_in.rs"]
mod work_in;

/// A page an elicitation asks to open, once the runtime that owns the question takes the reply.
#[derive(Debug)]
pub struct RequestPage {
    pub url: String,
    pub receipt: Option<AnswerReceipt>,
}

/// Where the thread works: the project and the branch of its checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Place {
    /// The checkout folder, used by links in the transcript.
    pub(crate) root: PathBuf,
    /// The checkout's id, which its `worktree://` links name.
    pub(crate) checkout: trama_core::CheckoutId,
    /// The project; none for a thread without a project (#155), which works in a folder of the
    /// instance.
    pub project: Option<String>,
    /// The checkout's branch; none outside git or on a detached head.
    pub branch: Option<String>,
    /// The projects attached to the thread (#150), by when they were added.
    pub attached: Vec<AttachedProject>,
    /// The members of virtual workspaces that can start a terminal, by alias.
    pub(crate) terminal_members: Vec<trama_runtime::Member>,
    /// The projects "Add Project to Thread" offers: the others of the instance, most recently
    /// opened first.
    pub attachable: Vec<trama_runtime::AttachableProject>,
    /// Whether the thread offers "Start Review" (L48): not a review, a merge thread or a
    /// subagent's thread.
    pub can_start_review: bool,
    /// Whether the thread works in a live isolated checkout.
    pub isolated: bool,
    /// Where a new thread of the project works, as `workspace.new_thread_checkout` says.
    pub new_thread_checkout: trama_runtime::CheckoutMode,
}

/// A project attached to the thread (#150): the alias the agent reaches it by, and its folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedProject {
    pub alias: String,
    pub root: PathBuf,
    pub(crate) checkout: trama_core::CheckoutId,
}

/// Why the composer of a subagent's thread takes no message (#169), as the reference.
pub const SUBAGENT_CANT_CONTINUE: &str =
    "This subagent is run by the agent that started it, so it can't be continued here.";
/// Why an earlier message of a subagent's thread is not edited (#169), as the reference.
pub const SUBAGENT_CANT_REVERT: &str = "A subagent run by its agent can't be reverted";
/// Why a subagent's thread is not forked (#169), as the reference.
pub const SUBAGENT_CANT_FORK: &str = "An attached subagent cannot create a fork.";

/// Why "Stop Subagent" did nothing: no turn of this app runs the subagent.
pub const SUBAGENT_NOT_RUNNING: &str = "The subagent is not running in this app.";

/// What the reference says when a project could not be added to the thread.
pub const ADD_PROJECT_FAILED: &str = "Couldn't add the project.";

/// The pieces of the turn under way, as its events bring them.
#[derive(Debug, Clone)]
struct Live {
    turn: TurnId,
    /// The prompt shown until the recorded turn holds it.
    prompt: Vec<Piece>,
    pieces: Vec<Piece>,
    outputs: HashMap<String, Piece>,
    delivered: HashSet<MessageId>,
    external: Vec<ContentBlock>,
    /// Where each block of the current response sits in `pieces`, by the block's index.
    blocks: HashMap<usize, usize>,
    /// Where the current response started in `pieces`, to drop it when the request is retried.
    response_start: usize,
    /// The message the comment replies streaming in the turn stand for, until it is recorded.
    replies: MessageId,
}

impl Live {
    fn new(turn: TurnId, prompt: Vec<Piece>) -> Self {
        Self {
            turn,
            prompt,
            pieces: Vec::new(),
            outputs: HashMap::new(),
            delivered: HashSet::new(),
            external: Vec::new(),
            blocks: HashMap::new(),
            response_start: 0,
            replies: MessageId::new(),
        }
    }

    /// The texts of the agent that answer comments, as they stream.
    fn reply_texts(&self) -> Vec<&str> {
        self.pieces
            .iter()
            .filter_map(|piece| match piece {
                Piece::Text(text) if text.contains("<comment-reply>") => Some(text.as_str()),
                _ => None,
            })
            .collect()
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
            TurnEvent::ToolFinished {
                id,
                content,
                is_error,
                duration_ms,
            } => {
                self.outputs.insert(
                    id.clone(),
                    Piece::Output {
                        id,
                        content,
                        failed: is_error,
                        duration_ms: Some(duration_ms),
                    },
                );
            }
            TurnEvent::Retrying { .. } => {
                self.pieces.truncate(self.response_start);
                self.blocks.clear();
            }
            TurnEvent::QueueRead { messages } => {
                self.delivered
                    .extend(messages.iter().map(|message| message.id));
                self.pieces
                    .extend(pieces(&messages).into_iter().map(Piece::fixed));
                self.next_response();
            }
            TurnEvent::TerminalUpdates { message } => {
                if self.delivered.insert(message.id) {
                    self.pieces
                        .extend(pieces([&message]).into_iter().map(Piece::fixed));
                }
                self.next_response();
            }
            TurnEvent::External(event) => external::apply(&mut self.external, event),
            _ => {}
        }
    }

    fn display(&self, record: Option<&TurnRecord>) -> Vec<Piece> {
        let mut turn = record.map_or_else(
            || self.prompt.clone(),
            |record| {
                pieces(
                    record
                        .messages
                        .iter()
                        .take_while(|message| message.role != Role::Assistant)
                        .filter(|message| !self.delivered.contains(&message.id)),
                )
            },
        );
        for piece in &self.pieces {
            turn.push(piece.clone());
            if let Piece::Tool { id, .. } = piece
                && let Some(output) = self.outputs.get(id)
            {
                turn.push(output.clone());
            }
        }
        turn.extend(content_pieces(Role::Assistant, &self.external, None));
        turn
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

struct Submission {
    /// The draft as the person wrote it, to put back if the thread refuses it.
    text: String,
    content: Vec<ContentBlock>,
    now: bool,
    /// The model the person chose in the selector (#151), which the turn runs on.
    model: Option<ModelSpec>,
    /// Where the empty thread's first turn works, as the person chose in "Work In" (#160).
    checkout: Option<trama_runtime::CheckoutMode>,
    with_comments: bool,
}

enum CommentDelivery {
    Recorded,
    Changed,
    Rejected,
}

impl CommentDelivery {
    fn from_result<T>(result: &Result<Result<T, RuntimeError>, tokio::task::JoinError>) -> Self {
        match result {
            Ok(Ok(_)) => Self::Recorded,
            Ok(Err(RuntimeError::ForkPrompt { source, .. })) => Self::from_error(source),
            Ok(Err(error)) => Self::from_error(error),
            Err(_) => Self::Rejected,
        }
    }

    const fn from_error(error: &RuntimeError) -> Self {
        match error {
            RuntimeError::PromptRecorded(_) => Self::Recorded,
            RuntimeError::Db(DbError::PendingCommentsChanged) => Self::Changed,
            _ => Self::Rejected,
        }
    }

    const fn recorded(&self) -> bool {
        matches!(self, Self::Recorded)
    }
}

fn with_model(prompt: Prompt, model: Option<ModelSpec>) -> Prompt {
    match model {
        Some(model) => prompt.with_model(model),
        None => prompt,
    }
}

/// What the thread shows when the turn's model does not read images (L40).
pub const IMAGES_NOT_SENT: &str = "This model doesn't accept images, so the images in this \
message were sent as a note.";

/// The reference's refusal of an edit whose message the conversation no longer has as it was.
pub const STALE_EDIT: &str = "The conversation changed while this message was being edited. \
Start the edit again before sending.";

/// An edit of an earlier prompt the person sent (L17), which waits for the turn under way to stop.
#[derive(Debug, Clone)]
struct PendingEdit {
    message: MessageId,
    text: String,
    /// The turn the prompt opened: it and the later turns make way for the edit.
    from: TurnId,
}

/// The catalog of the model selector (#151), how many times it was read, and whether the next
/// opening of the selector only shows the one just read.
#[derive(Default)]
struct Catalog {
    read: Option<ModelCatalog>,
    loads: u64,
    /// Each catalog that arrived, the partial ones of a read too (#237).
    revision: u64,
    loading: Option<Task<()>>,
    retry: Option<String>,
    dirty: bool,
}

/// The config options of the external agent of the next turn (#183), and the agent they are of.
#[derive(Default)]
struct AgentOptions {
    read: Option<(String, Vec<ConfigOption>)>,
    loading: Option<Task<()>>,
    pending_choice: Option<tokio::sync::watch::Receiver<()>>,
}

/// The levels of thinking effort of the model of the next turn (#183), and the model they are of.
#[derive(Default)]
struct Efforts {
    read: Option<((String, String), ModelEfforts)>,
    loading: Option<Task<()>>,
}

struct ContextRead {
    _task: Task<()>,
    dirty: bool,
}

/// The open thread.
/// "Compact Now" under way (#151): asked during a turn, it waits for the turn to end.
enum CompactNow {
    AfterTurn(Compaction),
    Running { _task: Task<()> },
}

/// A compaction mode of the thread, from the context menu (#180).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CompactionMode {
    Automatic,
    Soft,
}

/// The compaction the ring's menu asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compaction {
    /// "Compact Now" (#151), with the method of the settings.
    Now,
    /// "Soft Compaction" (#168), with no model request.
    Soft,
}

pub struct ThreadStore {
    host: Arc<Host>,
    thread: ThreadId,
    draft_buffer: Entity<Buffer>,
    recorded: Vec<TurnRecord>,
    /// Changes to the thread's recorded file revisions since the store opened (#205).
    file_revisions_changed: u64,
    /// The comment chains of the recorded transcript, and the ones shown, with the replies of the
    /// live turn as they stream (L87).
    recorded_comment_threads: Arc<[CommentThread]>,
    comment_threads: Arc<[CommentThread]>,
    /// The comments the person has not sent, kept with the thread (L87, #196).
    comment_draft: comment_draft::CommentDraft,
    /// The turn the store's last message opened, which the person may interrupt before the
    /// agent answers (#196).
    sent_turn: Option<comment_draft::SentTurn>,
    stopped_turn: Option<TurnId>,
    withdrawing: Option<TurnId>,
    pending_notes: usize,
    rail_messages: HashMap<MessageId, (usize, usize)>,
    queue: Vec<QueuedMessage>,
    place: Option<Place>,
    /// The thread this one is a fork of (#142), once read.
    fork_parent: Option<ThreadId>,
    /// The thread whose agent runs this subagent's thread (#169).
    subagent_parent: Option<ThreadId>,
    subagent_session: Option<external::SessionId>,
    /// The model of the last recorded turn.
    thread_model: Option<ModelSpec>,
    loaded: bool,
    /// Keep ended live turns visible until a snapshot includes their final records.
    live: Vec<Live>,
    cancel: Option<TurnCancellation>,
    submissions: Option<VecDeque<Submission>>,
    rejected: Vec<String>,
    rejected_comments: VecDeque<CommentGroup>,
    /// Which handle the store follows: a handle that send-now replaced is ignored.
    generation: u64,
    reloading: bool,
    reload_again: bool,
    /// The last failure to send or read, for the view to show.
    error: Option<String>,
    /// The requests of the thread that wait for the person, for the cards (#138).
    requests: Vec<OpenRequest>,
    /// The edit of an earlier prompt that waits for the turn under way to stop.
    edit: Option<PendingEdit>,
    /// How many forks of the thread the runtime is making (#142).
    forking: usize,
    /// The forks made, for the window to open.
    forks: VecDeque<Forked>,
    /// The texts the person attached to the draft (L40), by the id of their line.
    attachments: HashMap<String, Attachment>,
    /// A notice of the turn for the person, such as images its model did not read.
    notice: Option<String>,
    loading_place: Option<Task<()>>,
    /// The thread's inline terminals (#146), which outlive its view.
    terminals: Entity<ThreadTerminals>,
    /// The thread's highlights (#149), the newest first, and the read of them under way.
    highlights: Option<Vec<Highlight>>,
    loading_highlights: Option<Task<()>>,
    /// The model the person chose for the next turn (#151), and the catalog of the selector.
    chosen_model: Option<ModelSpec>,
    /// Where the empty thread's first turn works, as the person chose in "Work In" (#160).
    checkout_choice: Option<trama_runtime::CheckoutMode>,
    catalog: Catalog,
    efforts: Efforts,
    agent_options: AgentOptions,
    default_model: default_model::DefaultModel,
    /// The use of the context window the ring shows, and "Compact Now" under way.
    context: Option<ContextUsage>,
    loading_context: Option<ContextRead>,
    changing_compaction_mode: Option<Task<()>>,
    compacting: Option<CompactNow>,
    /// The skills the Merge button can run (#153), and their search under way.
    merge_skills: MergeSkills,
    finding_merge_skills: Option<Task<()>>,
    /// The results of the thread's land threads, the oldest first.
    lands: Vec<trama_core::LandResult>,
    /// The native subagents the thread started (#184), as their threads stand, for their cards.
    natives: HashMap<ThreadId, trama_runtime::NativeSubagent>,
    reading_natives: Option<Task<()>>,
    _events: Task<()>,
}

/// A fork of the thread the person made (#142), with the turn it opened, if any.
pub struct Forked {
    pub thread: ThreadId,
    /// The turn the fork's first prompt opened and the prompt, for the fork's store to follow.
    pub turn: Option<(TurnHandle, String)>,
    /// The first prompt to restore, when the fork was created but the send failed.
    pub(crate) failure: Option<(composer::Draft, String)>,
}

impl std::fmt::Debug for Forked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forked")
            .field("thread", &self.thread)
            .field("turn", &self.turn.as_ref().map(|(handle, _)| handle.turn()))
            .finish_non_exhaustive()
    }
}

/// A child resolved by the runtime, including its owner when it is an attached subagent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenSubthread {
    pub thread: ThreadId,
    pub attached_parent: Option<ThreadId>,
}

/// What the store tells the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThreadStoreEvent {
    /// A fork of the thread is ready to open, in [`ThreadStore::take_fork`].
    Forked,
    /// The origin needs to be visible to show why the fork was refused.
    ForkFailed,
    /// The composer asked the sidebar to archive the thread.
    ArchiveRequested,
    /// The person asked to open another thread from this one, as a subagent's (#169), as the
    /// primary thread.
    Open(ThreadId),
    /// The person asked to open a subagent's thread in a tab of the file pane (#210).
    OpenInTab(OpenSubthread),
}

impl gpui::EventEmitter<ThreadStoreEvent> for ThreadStore {}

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
    pub fn new(
        host: Arc<Host>,
        thread: ThreadId,
        subagent_parent: Option<ThreadId>,
        cx: &mut Context<Self>,
    ) -> Self {
        let events = Self::follow_instance(&host, thread, cx);
        let host_for_draft = Arc::clone(&host);
        let terminals = {
            let host = Arc::clone(&host);
            cx.new(|cx| ThreadTerminals::new(host, thread, cx))
        };
        let mut this = Self {
            host,
            thread,
            draft_buffer: cx.new(|cx| {
                let mut buffer = Buffer::local("", cx);
                if subagent_parent.is_some() {
                    buffer.set_capability(Capability::ReadOnly, cx);
                }
                buffer
            }),
            recorded: Vec::new(),
            file_revisions_changed: 0,
            recorded_comment_threads: Arc::from([]),
            comment_threads: Arc::from([]),
            comment_draft: comment_draft::CommentDraft::new(&host_for_draft, thread),
            sent_turn: None,
            stopped_turn: None,
            withdrawing: None,
            pending_notes: 0,
            rail_messages: HashMap::new(),
            queue: Vec::new(),
            place: None,
            fork_parent: None,
            subagent_parent,
            subagent_session: None,
            thread_model: None,
            loaded: false,
            live: Vec::new(),
            cancel: None,
            submissions: None,
            rejected: Vec::new(),
            rejected_comments: VecDeque::new(),
            generation: 0,
            reloading: false,
            reload_again: false,
            error: None,
            requests: Vec::new(),
            edit: None,
            forking: 0,
            forks: VecDeque::new(),
            attachments: HashMap::new(),
            notice: None,
            loading_place: None,
            terminals,
            highlights: None,
            loading_highlights: None,
            chosen_model: None,
            checkout_choice: None,
            catalog: Catalog::default(),
            efforts: Efforts::default(),
            agent_options: AgentOptions::default(),
            default_model: default_model::DefaultModel::default(),
            context: None,
            loading_context: None,
            changing_compaction_mode: None,
            compacting: None,
            merge_skills: MergeSkills::Unknown,
            finding_merge_skills: None,
            lands: Vec::new(),
            natives: HashMap::new(),
            reading_natives: None,
            _events: events,
        };
        this.reload_requests();
        this.reload(cx);
        this.load_place(cx);
        this.find_merge_skills(cx);
        this.load_comment_draft(cx);
        this.attach(cx);
        this
    }

    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// The host the store works through.
    pub(crate) const fn host(&self) -> &Arc<Host> {
        &self.host
    }

    /// The thread's inline terminals (#146).
    pub const fn terminals(&self) -> &Entity<ThreadTerminals> {
        &self.terminals
    }

    /// Whether the first read of the transcript came back.
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// The last finished turn included in the recorded transcript.
    pub(crate) fn last_finished(&self) -> Option<TurnId> {
        self.recorded
            .iter()
            .rev()
            .find(|record| record.turn.state.is_final())
            .map(|record| record.turn.id)
    }

    /// Changes to the thread's recorded file revisions since the store opened (#205).
    pub(crate) const fn file_revisions_changed(&self) -> u64 {
        self.file_revisions_changed
    }

    /// Whether a turn this store started is running.
    pub const fn is_running(&self) -> bool {
        self.cancel.is_some()
    }

    pub(crate) fn has_open_turn(&self) -> bool {
        self.is_running()
            || self
                .recorded
                .last()
                .is_some_and(|record| record.turn.state.is_open())
    }

    pub(crate) const fn is_forking(&self) -> bool {
        self.forking > 0
    }

    pub const fn place(&self) -> Option<&Place> {
        self.place.as_ref()
    }

    /// The thread this one is a fork of, if it is a fork.
    /// Whether "Start Review" is offered on the thread (L48).
    pub fn can_start_review(&self) -> bool {
        self.place
            .as_ref()
            .is_some_and(|place| place.can_start_review)
    }

    pub const fn fork_parent(&self) -> Option<ThreadId> {
        self.fork_parent
    }

    /// The model of the thread's last turn.
    pub fn model(&self) -> Option<&str> {
        self.thread_model.as_ref().map(|spec| spec.model.as_str())
    }

    /// The model the next turn runs on: the one the person chose in the selector (#151), the
    /// default model when the thread is on it (L187), or the one the last turn tells.
    pub fn next_model(&self) -> Option<&ModelSpec> {
        if self.uses_default_model() {
            return self.default_model().or(self.thread_model.as_ref());
        }
        self.chosen_model.as_ref().or(self.thread_model.as_ref())
    }

    /// The model's name in the bar, as the reference's "Opus 5.5": the name the catalog gives it
    /// once read, or its id.
    pub fn model_label(&self) -> String {
        self.next_model()
            .map(|spec| {
                self.catalog()
                    .and_then(|catalog| catalog.find(spec))
                    .map_or_else(|| spec.model.clone(), |model| model.name.clone())
            })
            .unwrap_or_default()
    }

    /// Chooses the model of the next turn (#151); the turn under way keeps its own.
    pub fn choose_model(&mut self, spec: ModelSpec, cx: &mut Context<Self>) {
        self.chosen_model = Some(spec);
        self.load_context(cx);
        self.load_efforts(cx);
        cx.notify();
    }

    /// The levels of thinking effort of the model of the next turn, once read.
    pub fn model_efforts(&self) -> Option<&ModelEfforts> {
        let spec = self.next_model()?;
        self.efforts
            .read
            .as_ref()
            .filter(|((provider, model), _)| *provider == spec.provider && *model == spec.model)
            .map(|(_, efforts)| efforts)
    }

    /// The config options of the external agent of the next turn, once read; none for the native
    /// agent.
    pub fn agent_options(&self) -> Option<&[ConfigOption]> {
        let spec = self.next_model()?;
        self.agent_options
            .read
            .as_ref()
            .filter(|(provider, _)| *provider == spec.provider)
            .map(|(_, options)| options.as_slice())
    }

    /// Shows these options of the external agent `provider` without asking it, as the screenshots
    /// of the footer do (#183).
    pub fn preview_agent_options(
        &mut self,
        provider: &str,
        options: Vec<ConfigOption>,
        cx: &mut Context<Self>,
    ) {
        self.agent_options.loading = None;
        self.agent_options.read = Some((provider.to_owned(), options));
        cx.notify();
    }

    /// Keeps the value of one of the agent's options for the thread (#183), and reads the options
    /// again after.
    pub fn choose_agent_option(
        &mut self,
        config_id: String,
        value: AgentOptionValue,
        cx: &mut Context<Self>,
    ) {
        let Some(provider) = self.next_model().map(|spec| spec.provider.clone()) else {
            return;
        };
        if let Some((loaded, options)) = &mut self.agent_options.read
            && *loaded == provider
            && let Some(option) = options
                .iter_mut()
                .find(|option| option.config_id == config_id)
        {
            match (&mut option.value, &value) {
                (ConfigValue::Select { current_value, .. }, AgentOptionValue::Select(value)) => {
                    current_value.clone_from(value);
                }
                (ConfigValue::Boolean { current_value }, AgentOptionValue::Boolean(value)) => {
                    *current_value = *value;
                }
                _ => {}
            }
        }
        cx.notify();
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let asked = provider.clone();
        let (done, pending) = tokio::sync::watch::channel(());
        let previous = self.agent_options.pending_choice.replace(pending);
        let kept = self.host.spawn(async move {
            if let Some(mut previous) = previous {
                previous.changed().await.ok();
            }
            let result = runtime
                .set_agent_option(thread, &asked, &config_id, value)
                .await;
            drop(done);
            result
        });
        self.agent_options.loading = Some(cx.spawn(async move |this, cx| {
            if let Err(error) = flatten(kept.await) {
                tracing::warn!(%thread, %error, "the agent's option could not be kept");
            }
            this.update(cx, |this, cx| this.read_agent_options(provider, cx))
                .ok();
        }));
    }

    /// Reads the options of the external agent `provider` for the thread; the ones read before
    /// stay until the new ones come.
    fn read_agent_options(&mut self, provider: String, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let asked = provider.clone();
        let read = self
            .host
            .spawn(async move { runtime.agent_options(thread, &asked).await });
        self.agent_options.loading = Some(cx.spawn(async move |this, cx| {
            let options = flatten(read.await).unwrap_or_else(|error| {
                tracing::warn!(%thread, %error, "the agent's options could not be read");
                Vec::new()
            });
            this.update(cx, |this, cx| {
                this.agent_options.read = Some((provider, options));
                cx.notify();
            })
            .ok();
        }));
    }

    /// Reads the levels of the model of the next turn, unless they are of it already, and the
    /// options of its agent.
    fn load_efforts(&mut self, cx: &Context<Self>) {
        let Some(spec) = self.next_model().cloned() else {
            return;
        };
        if self.agent_options().is_none() {
            self.read_agent_options(spec.provider.clone(), cx);
        }
        if self.model_efforts().is_some() {
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let key = (spec.provider.clone(), spec.model.clone());
        let read = self
            .host
            .spawn(async move { runtime.model_efforts(thread, &spec).await });
        self.efforts.loading = Some(cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| {
                let efforts = read.unwrap_or_else(|error| {
                    tracing::warn!(%thread, %error, "the model's effort levels could not be read");
                    ModelEfforts::default()
                });
                this.efforts.read = Some((key, efforts));
                cx.notify();
            })
            .ok();
        }));
    }

    /// The catalog of the model selector, once read.
    pub const fn catalog(&self) -> Option<&ModelCatalog> {
        self.catalog.read.as_ref()
    }

    /// How many times the catalog was read to the end.
    pub const fn catalog_loads(&self) -> u64 {
        self.catalog.loads
    }

    /// Changes with each catalog that arrives, the partial ones of a read too, for the open
    /// selector to show the sources that already listed their models (#237).
    pub const fn catalog_revision(&self) -> u64 {
        self.catalog.revision
    }

    /// The selector opens: it reads the catalog again, and the open selector lists the new one
    /// when it arrives.
    ///
    /// It also looks for the local model servers again in the background (L185): the catalog just
    /// read stays until the probe ends, and the catalog is read again after it.
    pub fn open_catalog(&mut self, cx: &mut Context<Self>) -> Task<()> {
        self.load_catalog(cx);
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let cancel = trama_runtime::CancellationToken::new();
        let guard = cancel.clone().drop_guard();
        let probe = self.host.spawn(async move {
            cancel
                .run_until_cancelled(runtime.reprobe_local_servers(thread))
                .await;
        });
        cx.spawn(async move |this, cx| {
            let _guard = guard;
            probe.await.ok();
            this.update(cx, |this, cx| this.load_catalog(cx)).ok();
        })
    }

    /// "Retry" of a source whose models failed to load: an external agent is checked again, as
    /// the detection of the opening does, then the catalog is read again.
    pub fn retry_source(&mut self, source: &str, cx: &Context<Self>) {
        if self.catalog.retry.is_some() {
            return;
        }
        self.catalog.retry = Some(source.to_owned());
        if self.catalog.loading.is_none() {
            self.read_catalog(cx);
        }
    }

    pub fn retrying_source(&self) -> Option<&str> {
        self.catalog.retry.as_deref()
    }

    /// Reads the catalog of the model selector again: the providers' models and the agents'.
    pub fn load_catalog(&mut self, cx: &Context<Self>) {
        self.load_default_model(cx);
        if self.catalog.loading.is_some() {
            self.catalog.dirty = true;
        } else {
            self.read_catalog(cx);
        }
    }

    fn read_catalog(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let retry = self.catalog.retry.clone();
        let retrying = retry.is_some();
        let (updates, mut arrived) = tokio::sync::mpsc::unbounded_channel();
        let read = self.host.spawn(async move {
            runtime
                .watch_model_catalog(thread, retry.as_deref(), updates)
                .await
        });
        self.catalog.loading = Some(cx.spawn(async move |this, cx| {
            while let Some(partial) = arrived.recv().await {
                let updated = this.update(cx, |this, cx| {
                    this.catalog.apply(partial, retrying);
                    this.catalog.revision += 1;
                    cx.notify();
                });
                if updated.is_err() {
                    return;
                }
            }
            let read = flatten(read.await);
            this.update(cx, |this, cx| {
                this.catalog.loading = None;
                if retrying {
                    this.catalog.retry = None;
                    this.load_default_model(cx);
                }
                if let Err(error) = read {
                    tracing::warn!(%thread, %error, "the model catalog could not be read");
                    this.catalog.read.get_or_insert_with(ModelCatalog::default);
                }
                this.catalog.loads += 1;
                this.catalog.revision += 1;
                if std::mem::take(&mut this.catalog.dirty) || this.catalog.retry.is_some() {
                    this.read_catalog(cx);
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// The use of the context window, once read (#151).
    pub const fn context_usage(&self) -> Option<&ContextUsage> {
        self.context.as_ref()
    }

    /// Reads the use of the context window again.
    pub fn load_context(&mut self, cx: &mut Context<Self>) {
        if let Some(loading) = &mut self.loading_context {
            loading.dirty = true;
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let selected = self.chosen_model.clone();
        let read = self.host.spawn(async move {
            runtime
                .context_usage_for_model(thread, selected.as_ref())
                .await
        });
        let task = cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| {
                if this
                    .loading_context
                    .take()
                    .is_some_and(|loading| loading.dirty)
                {
                    this.load_context(cx);
                    return;
                }
                match read {
                    Ok(usage) => {
                        this.context = Some(usage);
                        cx.notify();
                    }
                    Err(error) => {
                        tracing::warn!(%thread, %error, "the context usage could not be read");
                    }
                }
            })
            .ok();
        });
        self.loading_context = Some(ContextRead {
            _task: task,
            dirty: false,
        });
    }

    /// Whether "Compact Now" is compacting the thread, or waits for its turn to end.
    pub const fn compacting(&self) -> bool {
        self.compacting.is_some()
    }

    /// Whether "Automatic Compaction" or "Soft Compaction" is changing the thread's mode.
    pub const fn changing_compaction_mode(&self) -> bool {
        self.changing_compaction_mode.is_some()
    }

    /// "Automatic Compaction" (#168): turns the compaction at the trigger on or off, for this
    /// thread alone (#180).
    pub fn toggle_automatic_compaction(&mut self, cx: &mut Context<Self>) {
        self.toggle_compaction_mode(CompactionMode::Automatic, cx);
    }

    /// "Soft Compaction" (#180): turns the thread's soft compaction on or off.
    pub fn toggle_soft_compaction(&mut self, cx: &mut Context<Self>) {
        self.toggle_compaction_mode(CompactionMode::Soft, cx);
    }

    fn toggle_compaction_mode(&mut self, mode: CompactionMode, cx: &mut Context<Self>) {
        if self.changing_compaction_mode() {
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let changed = self.host.spawn(async move {
            match mode {
                CompactionMode::Automatic => runtime.toggle_automatic_compaction(thread).await,
                CompactionMode::Soft => runtime.toggle_soft_compaction(thread).await,
            }
        });
        self.changing_compaction_mode = Some(cx.spawn(async move |this, cx| {
            let changed = flatten(changed.await);
            this.update(cx, |this, cx| {
                this.changing_compaction_mode = None;
                if let Err(error) = changed {
                    this.fail(&error, cx);
                }
                this.load_context(cx);
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// "Compact Now" (#151): compacts the thread; during a turn it waits for the turn to end, as
    /// the reference does, and a refusal shows as the thread's error.
    pub fn compact_now(&mut self, cx: &mut Context<Self>) {
        self.compact(Compaction::Now, cx);
    }

    /// "Soft Compaction" (#168): trims the old tool results now, as "Compact Now" otherwise does.
    pub fn soft_compact(&mut self, cx: &mut Context<Self>) {
        self.compact(Compaction::Soft, cx);
    }

    fn compact(&mut self, compaction: Compaction, cx: &mut Context<Self>) {
        if self.compacting() {
            return;
        }
        if self.has_open_turn() {
            self.compacting = Some(CompactNow::AfterTurn(compaction));
            cx.notify();
            return;
        }
        self.error = None;
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let compacted = self.host.spawn(async move {
            match compaction {
                Compaction::Now => runtime.compact_now(thread).await,
                Compaction::Soft => runtime.soft_compact(thread).await,
            }
        });
        self.compacting = Some(CompactNow::Running {
            _task: cx.spawn(async move |this, cx| {
                let compacted = compacted.await;
                this.update(cx, |this, cx| {
                    this.compacting = None;
                    if matches!(
                        compacted,
                        Ok(Err(RuntimeError::CompactNow(
                            trama_runtime::CompactNowRefusal::TurnRunning
                        )))
                    ) {
                        this.compacting = Some(CompactNow::AfterTurn(compaction));
                        this.reload(cx);
                        return;
                    }
                    if let Err(error) = flatten(compacted) {
                        this.fail(&error, cx);
                    }
                    this.load_context(cx);
                    cx.notify();
                })
                .ok();
            }),
        });
        cx.notify();
    }

    pub fn error(&self) -> Option<&str> {
        self.error.as_deref()
    }

    /// The notice of the turn for the person, such as [`IMAGES_NOT_SENT`].
    pub fn notice(&self) -> Option<&str> {
        self.notice.as_deref().or_else(|| {
            self.recorded
                .last()
                .filter(|record| record.images_not_sent != 0)
                .map(|_| IMAGES_NOT_SENT)
        })
    }

    /// Keeps the text the person attached to the draft and gives the id of its line.
    pub fn add_attachment(&mut self, attachment: Attachment) -> String {
        let id = format!("paste-{}", MessageId::new());
        self.attachments.insert(id.clone(), attachment);
        id
    }

    /// The blocks the draft's markdown sends, with its images and attachments.
    pub fn content(&self, text: &str) -> Vec<ContentBlock> {
        composer::blocks(text, &self.attachments)
    }

    pub(crate) const fn draft_buffer(&self) -> &Entity<Buffer> {
        &self.draft_buffer
    }

    pub(crate) fn restore_draft(&mut self, draft: composer::Draft, cx: &mut Context<Self>) {
        self.restore_attachments(draft.attachments);
        self.restore_work_in(draft.checkout);
        if let Some(model) = draft.model {
            self.choose_model(model, cx);
        }
        self.draft_buffer
            .update(cx, |buffer, cx| buffer.set_text(draft.text, cx));
    }

    pub(crate) fn draft(&self, text: String) -> composer::Draft {
        let attachments = text
            .lines()
            .filter_map(composer::attachment_id)
            .filter_map(|id| {
                self.attachments
                    .get(id)
                    .map(|attachment| (id.to_owned(), attachment.clone()))
            })
            .collect();
        composer::Draft {
            text,
            attachments,
            model: self.chosen_model.clone(),
            checkout: self.first_checkout(),
        }
    }

    pub(crate) fn restore_attachments(&mut self, attachments: HashMap<String, Attachment>) {
        self.attachments.extend(attachments);
    }

    /// Keeps the image as an asset of the thread, for the draft to show and send.
    pub fn save_image(
        &self,
        bytes: Vec<u8>,
        media_type: &'static str,
    ) -> tokio::task::JoinHandle<Result<ImageBlock, RuntimeError>> {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        self.host
            .spawn(async move { runtime.save_image(thread, bytes, media_type).await })
    }

    /// The files and folders of the thread's checkout that best match `query`, for the mentions'
    /// "Files & Directories" (#173); a folder's path ends with `/`.
    pub fn search_entries(
        &self,
        query: String,
        limit: usize,
    ) -> tokio::task::JoinHandle<Result<Vec<String>, RuntimeError>> {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        self.host.spawn(async move {
            let found = runtime.search_thread_entries(thread, &query, limit).await?;
            Ok(found.into_iter().map(|found| found.path).collect())
        })
    }

    /// The other visible threads the person can mention (#173), in the sidebar's order: the
    /// projects' threads, then the ones without a project.
    pub fn mention_threads(
        &self,
    ) -> tokio::task::JoinHandle<Result<Vec<ThreadChoice>, RuntimeError>> {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        self.host.spawn(async move {
            let listed = runtime.instance_threads().await?;
            Ok(listed
                .projects
                .iter()
                .flat_map(|project| &project.threads)
                .chain(&listed.threads)
                .filter(|summary| summary.thread.id != thread)
                .map(|summary| ThreadChoice {
                    id: summary.thread.id,
                    title: summary
                        .thread
                        .title
                        .clone()
                        .unwrap_or_else(|| crate::sidebar_data::UNTITLED.to_owned()),
                })
                .collect())
        })
    }

    /// The skills the person can invoke with `/name` in the thread's checkout (#147).
    pub fn invocable_skills(
        &self,
    ) -> tokio::task::JoinHandle<Result<Vec<SkillChoice>, RuntimeError>> {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        self.host.spawn(async move {
            let checkout = runtime.thread_checkout(thread).await?;
            let catalog = runtime.skills(checkout.root).await?;
            Ok(catalog
                .skills()
                .iter()
                .filter(|skill| skill.user_invocable)
                .map(|skill| SkillChoice {
                    name: skill.name.clone(),
                    description: skill.description.clone(),
                })
                .collect())
        })
    }

    /// Reads the bytes of one of the thread's images.
    pub fn read_image(
        &self,
        asset: String,
    ) -> tokio::task::JoinHandle<Result<Vec<u8>, RuntimeError>> {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        self.host
            .spawn(async move { runtime.image(thread, &asset).await })
    }

    /// The requests that wait for the person, the oldest first.
    pub fn requests(&self) -> &[OpenRequest] {
        &self.requests
    }

    /// When the usage limit the open turn waits for resets, if it waits: the turn resumes alone
    /// then (Retomada automática).
    pub fn usage_limit(&self) -> Option<Timestamp> {
        match self.recorded.last()?.turn.state {
            TurnState::Waiting { resume_at } => Some(resume_at),
            _ => None,
        }
    }

    /// Answers the request with the key by the choice of its card. Another view may have answered
    /// it first; then nothing changes. A page the question asks the person to open comes back,
    /// for the view to open.
    pub fn answer(
        &mut self,
        key: u64,
        choice: &str,
        content: Option<Map<String, Value>>,
        cx: &mut Context<Self>,
    ) -> Option<RequestPage> {
        let open = self.requests.iter().find(|open| open.key.get() == key)?;
        let page = answer(&open.request, choice, content);
        self.reload_requests();
        cx.notify();
        page
    }

    /// The thread's comment chains (#177), from its recorded messages: each comment the person's
    /// messages delivered, with the agent's replies since.
    pub const fn comment_threads(&self) -> &Arc<[CommentThread]> {
        &self.comment_threads
    }

    /// The recorded chains with the replies of the live turn as far as they came.
    fn show_live_replies(&mut self) {
        let live = self
            .live
            .last()
            .filter(|_| self.is_running())
            .map(|live| (live.replies, live.reply_texts()))
            .filter(|(_, texts)| !texts.is_empty());
        let shown: Arc<[CommentThread]> = match live {
            Some((message, texts)) => {
                let delivery = self.recorded.last().and_then(|record| {
                    record
                        .messages
                        .iter()
                        .rfind(|message| message.role == Role::User)
                });
                trama_core::with_live_replies(
                    &self.recorded_comment_threads,
                    message,
                    &texts,
                    delivery.map(|message| message.id),
                )
                .into()
            }
            None => Arc::clone(&self.recorded_comment_threads),
        };
        if shown.as_ref() != self.comment_threads.as_ref() {
            self.comment_threads = shown;
        }
    }

    /// Sends the comments (#177), with the draft's text when there is one, as a message of the
    /// person: it opens a turn or, with one running, enters the queue; `now` sends it now (D16).
    pub fn send_comments(
        &mut self,
        text: Option<String>,
        groups: Vec<CommentGroup>,
        now: bool,
        cx: &mut Context<Self>,
    ) {
        let text = text.unwrap_or_default();
        if self.refuse_on_subagent(Some(text.clone()), SUBAGENT_CANT_CONTINUE, cx) {
            self.rejected_comments.extend(groups);
            return;
        }
        self.begin_comment_delivery(&groups);
        let content = self.content_with_comments(&text, groups);
        self.submit(
            Submission {
                text,
                content,
                now,
                model: self.chosen_model.clone(),
                checkout: self.first_checkout(),
                with_comments: true,
            },
            cx,
        );
    }

    /// "Send Comment to Fork" (#177): sends the comments, with the draft's text when there is
    /// one, to a new fork of the thread, which opens with them.
    pub fn send_comments_to_fork(
        &mut self,
        text: Option<String>,
        groups: Vec<CommentGroup>,
        cx: &mut Context<Self>,
    ) {
        if self.refuse_on_subagent(text.clone(), SUBAGENT_CANT_FORK, cx) {
            self.rejected_comments.extend(groups);
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let shown = text.clone().unwrap_or_default();
        let content = self.content_with_comments(&shown, groups.clone());
        let prompt = with_model(
            Prompt::new(content).with_pending_comments(thread, groups.clone()),
            self.chosen_model.clone(),
        );
        let flushed = self.flush_comment_draft();
        let draft = text.map(|text| self.draft(text));
        let made = self.host.spawn(async move {
            if flushed.await != Ok(true) {
                return Err(RuntimeError::PendingCommentWrite);
            }
            let (fork, sent) = runtime.send_to_fork(thread, prompt).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: fork.id,
                turn: sent.started().map(|handle| (handle, shown)),
                failure: None,
            })
        });
        self.await_fork(made, draft, String::new(), groups, cx);
    }

    fn content_with_comments(&self, text: &str, groups: Vec<CommentGroup>) -> Vec<ContentBlock> {
        let mut content = self.content(text);
        if !groups.is_empty() {
            content.push(ContentBlock::Comments(Comments { groups }));
        }
        content
    }

    /// The thread's highlights (#149), the newest first.
    pub fn highlights(&self) -> &[Highlight] {
        self.highlights.as_deref().unwrap_or_default()
    }

    pub(crate) const fn highlights_loaded(&self) -> bool {
        self.highlights.is_some()
    }

    /// Keeps the excerpt as a highlight of the thread; the store reads the highlights again when
    /// the runtime tells they changed.
    pub fn add_highlight(&mut self, highlight: NewHighlight, cx: &mut Context<Self>) {
        self.write_highlight(highlight, None, cx);
    }

    pub(crate) fn add_comment_note(
        &mut self,
        highlight: NewHighlight,
        group: CommentGroup,
        cx: &Context<Self>,
    ) {
        self.pending_notes += 1;
        self.write_highlight(highlight, Some(group), cx);
    }

    fn write_highlight(
        &self,
        highlight: NewHighlight,
        comment: Option<CommentGroup>,
        cx: &Context<Self>,
    ) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let added = self
            .host
            .spawn(async move { runtime.add_highlight(thread, highlight).await });
        cx.spawn(async move |this, cx| {
            let added = flatten(added.await);
            this.update(cx, |this, cx| {
                if let Some(group) = comment {
                    this.pending_notes -= 1;
                    if added.is_ok() {
                        this.remove_saved_comments(vec![group]);
                    } else {
                        this.rejected_comments.push_back(group);
                    }
                }
                if let Err(error) = added {
                    this.fail(&error, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Deletes the thread's highlight ("Delete Highlight").
    pub fn delete_highlight(&mut self, highlight: HighlightId, cx: &mut Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let deleted = self
            .host
            .spawn(async move { runtime.delete_highlight(thread, highlight).await });
        cx.spawn(async move |this, cx| {
            let result = flatten(deleted.await);
            this.update(cx, |this, cx| match result {
                Ok(true) => {}
                Ok(false) => this.reload_highlights(cx),
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Reads the thread's highlights again, in place of a read under way.
    fn reload_highlights(&mut self, cx: &Context<Self>) {
        let (runtime, thread) = (self.host.runtime().clone(), self.thread);
        let read = self
            .host
            .spawn(async move { runtime.highlights(thread).await });
        self.loading_highlights = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| match flatten(read) {
                Ok(highlights) if this.highlights.as_ref() != Some(&highlights) => {
                    this.highlights = Some(highlights);
                    cx.notify();
                }
                Ok(_) => {}
                Err(error) => {
                    tracing::warn!(%thread, %error, "the thread's highlights could not be read");
                }
            })
            .ok();
        }));
    }

    fn reload_requests(&mut self) {
        self.requests = self.host.runtime().open_requests(self.thread);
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
                        ContentBlock::Text { text } => Some(text.as_str()),
                        ContentBlock::Image(_) => Some("image"),
                        ContentBlock::Attachment(attachment) => Some(attachment.name.as_str()),
                        _ => None,
                    })
                    .map(str::to_owned)
                    .chain(queued.content.iter().filter_map(|block| match block {
                        ContentBlock::Comments(comments) => Some(comments.label()),
                        _ => None,
                    }))
                    .collect::<Vec<_>>()
                    .join("\n")
            })
            .collect()
    }

    /// The pieces of every turn, the live ones included. With an edit of an earlier prompt under
    /// way, the turns from the edited one on make way for the edited prompt.
    pub fn turns(&self) -> Vec<Vec<Piece>> {
        if let Some(edit) = &self.edit {
            let mut turns: Vec<Vec<Piece>> = self
                .recorded
                .iter()
                .take_while(|record| record.turn.id != edit.from)
                .map(|record| with_durations(pieces(&record.messages), &record.tool_durations))
                .collect();
            turns.push(vec![Piece::User(edit.text.clone())]);
            return turns;
        }
        let mut live: HashMap<_, _> = self.live.iter().map(|live| (live.turn, live)).collect();
        let mut turns = self
            .recorded
            .iter()
            .map(|record| {
                let shown = match live.remove(&record.turn.id) {
                    Some(live) => live.display(Some(record)),
                    None => recorded_pieces(&record.messages),
                };
                (
                    Some(record.turn.started_at),
                    self.settled(
                        with_durations(shown, &record.tool_durations),
                        &record.turn.state,
                    ),
                )
            })
            .collect::<Vec<_>>();
        turns.extend(
            self.live
                .iter()
                .filter(|item| live.contains_key(&item.turn))
                .map(|item| {
                    (
                        None,
                        self.settled(item.display(None), &TurnState::Streaming),
                    )
                }),
        );
        land::with_lands(turns, &self.lands)
    }

    /// The pieces of a turn now in `state`: each subagent's card with the state the turn left it
    /// in, and what a parent sent its subagent only in the subagent's thread (#169). A native
    /// subagent's card follows the `spawn_subthread` result that started it, with the state its
    /// own thread has now (#184).
    fn settled(&self, pieces: Vec<Piece>, state: &TurnState) -> Vec<Piece> {
        let subagent = self.subagent_parent.is_some();
        let mut spawns = HashSet::new();
        let mut settled = Vec::with_capacity(pieces.len());
        for piece in pieces {
            match piece {
                Piece::Delegated { recipient, .. }
                    if !subagent
                        || recipient.as_ref().is_some_and(|recipient| {
                            self.subagent_session.as_ref() != Some(recipient)
                        }) => {}
                Piece::Subagent(mut card) => {
                    card.state = card_state(card.state.session(), state);
                    settled.push(Piece::Subagent(card));
                }
                Piece::Tool {
                    ref id, ref name, ..
                } if name == trama_runtime::SPAWN_SUBTHREAD => {
                    spawns.insert(id.clone());
                    settled.push(piece);
                }
                Piece::Output {
                    ref id,
                    ref content,
                    failed: false,
                    ..
                } if spawns.remove(id) => {
                    let card = crate::transcript::spawned_child(content)
                        .and_then(|(thread, failed)| self.native_card(thread, failed));
                    settled.push(piece);
                    settled.extend(card.map(Piece::Subagent));
                }
                piece => settled.push(piece),
            }
        }
        settled
    }

    /// The card of the native subagent of the thread, as its thread stands when the store read
    /// it, or as its start went before that.
    fn native_card(&self, thread: ThreadId, failed: bool) -> Option<SubagentCard> {
        let native = self.natives.get(&thread)?;
        let state = if failed && !native.started {
            SubagentState::Failed
        } else {
            crate::transcript::native_card_state(native)
        };
        Some(SubagentCard {
            key: SubagentKey::Thread(thread),
            title: native
                .title
                .clone()
                .unwrap_or_else(|| crate::transcript::UNTITLED_SUBAGENT.to_owned()),
            state,
        })
    }

    /// The sidebar also sees changes from other processes that this store's events cannot see.
    pub(crate) fn native_queue_changed(&self, data: &crate::sidebar_data::SidebarData) -> bool {
        data.all_threads().chain(&data.archived).any(|row| {
            self.natives.get(&row.id).is_some_and(|native| {
                native.queued != (row.progress == trama_runtime::Progress::Queued)
            })
        })
    }

    /// Reads again how the native subagents of the thread stand (#184).
    pub(crate) fn reload_natives(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self
            .host
            .spawn(async move { runtime.native_subagents(thread).await });
        self.reading_natives = Some(cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| match flatten(read) {
                Ok(natives) => {
                    let natives: HashMap<_, _> = natives
                        .into_iter()
                        .map(|native| (native.thread, native))
                        .collect();
                    if natives != this.natives {
                        this.natives = natives;
                        cx.notify();
                    }
                }
                Err(error) => {
                    tracing::warn!(%thread, %error, "the thread's subagents could not be read");
                }
            })
            .ok();
        }));
    }

    /// The subagents the thread's turns started (#169), each once, with its latest state, for the
    /// bottom bar's list.
    pub fn subagents(&self) -> Vec<SubagentCard> {
        let mut cards: Vec<SubagentCard> = Vec::new();
        for piece in self.turns().into_iter().flatten() {
            if let Piece::Subagent(card) = piece {
                match cards.iter_mut().find(|known| known.key == card.key) {
                    Some(known) => *known = card,
                    None => cards.push(card),
                }
            }
        }
        cards
    }

    /// The thread whose agent runs this one, if it is a subagent's thread (#169).
    pub const fn subagent_parent(&self) -> Option<ThreadId> {
        self.subagent_parent
    }

    /// Refuses what a subagent's thread does not take (#169), with the reference's reason, and
    /// gives the text back to the draft.
    pub(crate) fn refuse_on_subagent(
        &mut self,
        text: Option<String>,
        reason: &str,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.subagent_parent.is_none() {
            return false;
        }
        self.rejected.extend(text.filter(|text| !text.is_empty()));
        self.fail(reason, cx);
        true
    }

    /// Opens the thread of the subagent (#169, #184), once the runtime finds the one of a session:
    /// as the primary thread, or in a tab of the file pane (#210).
    pub fn open_subagent(&self, key: SubagentKey, in_tab: bool, cx: &mut Context<Self>) {
        let parent = self.thread;
        let attached_parent = matches!(&key, SubagentKey::Session(_)).then_some(parent);
        let open = move |thread| {
            if in_tab {
                ThreadStoreEvent::OpenInTab(OpenSubthread {
                    thread,
                    attached_parent,
                })
            } else {
                ThreadStoreEvent::Open(thread)
            }
        };
        let runtime = self.host.runtime().clone();
        let found = self.host.spawn(async move {
            match key {
                SubagentKey::Thread(thread) => {
                    runtime.thread_checkout(thread).await.map(|_| Some(thread))
                }
                SubagentKey::Session(session) => runtime.subagent_thread(parent, session).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let found = found.await;
            this.update(cx, |this, cx| match flatten(found) {
                Ok(Some(thread)) => cx.emit(open(thread)),
                Ok(None) => {}
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// "Stop Subagent" (#169, #187): asks the agent to stop the subagent of the session, or stops
    /// the turn of the native subagent, whose card says "Stopped" once it ends.
    pub fn stop_subagent(&mut self, key: SubagentKey, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let parent = self.thread;
        let idle = if matches!(&key, SubagentKey::Thread(_)) {
            "The subagent is no longer running."
        } else {
            SUBAGENT_NOT_RUNNING
        };
        let stopped = self.host.spawn(async move {
            let thread = match key {
                SubagentKey::Thread(thread) => thread,
                SubagentKey::Session(session) => {
                    let Some(thread) = runtime.subagent_thread(parent, session).await? else {
                        return Ok(false);
                    };
                    thread
                }
            };
            runtime.stop_subagent(thread).await
        });
        cx.spawn(async move |this, cx| {
            let stopped = stopped.await;
            this.update(cx, |this, cx| match flatten(stopped) {
                Ok(true) => {}
                Ok(false) => this.fail(idle, cx),
                Err(error) => this.fail(&error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Whether the window needs this store even when another thread is selected.
    pub(crate) fn is_busy(&self) -> bool {
        self.submissions.is_some()
            || self.is_running()
            || self.compacting.is_some()
            || !self.rejected.is_empty()
            || !self.rejected_comments.is_empty()
            || self.withdrawing.is_some()
            || self.pending_notes != 0
            || self.edit.is_some()
            || self.is_forking()
            || !self.forks.is_empty()
    }

    /// Whether an edit of an earlier prompt waits to be sent.
    pub const fn is_editing(&self) -> bool {
        self.edit.is_some()
    }

    /// Sends `text` in place of the earlier prompt `message` (L17): the prompt and everything
    /// after it make way for a turn with the text. A turn under way stops first, as the reference's
    /// "Sending this edit will remove later messages and stop any in-progress response."
    pub fn edit(&mut self, message: MessageId, text: String, cx: &mut Context<Self>) {
        if self.refuse_on_subagent(Some(text.clone()), SUBAGENT_CANT_REVERT, cx) {
            return;
        }
        let original = self
            .recorded
            .iter()
            .flat_map(|record| &record.messages)
            .find(|found| found.id == message);
        let Some(original) = original.filter(|_| self.edit.is_none()) else {
            self.rejected.push(text);
            self.fail(STALE_EDIT, cx);
            return;
        };
        for (index, block) in original.content.iter().enumerate() {
            if let ContentBlock::Attachment(attachment) = block {
                let id = composer::recorded_attachment_id(message, index);
                self.attachments.insert(id, attachment.clone());
            }
        }
        self.edit = Some(PendingEdit {
            message,
            text,
            from: original.turn_id,
        });
        self.error = None;
        if self.is_running() {
            self.stop_all();
        } else {
            self.send_edit(cx);
        }
        cx.notify();
    }

    /// Stops the turn shown and, through its handle, any the queue opens after it.
    fn stop_all(&self) {
        if let Some(cancel) = &self.cancel {
            for live in &self.live {
                cancel.cancel_turn(live.turn);
            }
        }
    }

    fn send_edit(&self, cx: &Context<Self>) {
        let Some(edit) = self.edit.clone() else {
            return;
        };
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let prompt = with_model(
            Prompt::new(self.content(&edit.text)),
            self.chosen_model.clone(),
        );
        let pending = self.default_model.pending.clone();
        let sent = self.host.spawn(async move {
            if let Some(mut pending) = pending {
                pending.changed().await.ok();
            }
            runtime.edit_message(thread, edit.message, prompt).await
        });
        cx.spawn(async move |this, cx| {
            let sent = sent.await;
            this.update(cx, |this, cx| {
                this.edit = None;
                match sent {
                    Ok(Ok(Sent::Started(handle))) => {
                        let kept = this
                            .recorded
                            .iter()
                            .position(|record| record.turn.id == edit.from)
                            .unwrap_or(this.recorded.len());
                        this.recorded.truncate(kept);
                        this.live.clear();
                        this.follow(handle, edit.text, cx);
                    }
                    // A native child waits for a slot for the edited turn (L122), "Queued".
                    Ok(Ok(Sent::Queued(_))) => this.reload(cx),
                    Ok(Err(error)) => {
                        this.rejected.push(edit.text);
                        let stale = matches!(
                            error,
                            RuntimeError::Db(
                                DbError::NotFound { .. } | DbError::MessageNotEditable { .. }
                            )
                        );
                        let message = if stale {
                            STALE_EDIT.to_owned()
                        } else {
                            error.to_string()
                        };
                        this.fail(&message, cx);
                    }
                    Err(error) => {
                        this.rejected.push(edit.text);
                        this.fail(&error.to_string(), cx);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// Sends the text to the thread, following the turn it opens or refreshing the queue.
    pub fn send(&mut self, text: String, cx: &mut Context<Self>) {
        if self.refuse_on_subagent(Some(text.clone()), SUBAGENT_CANT_CONTINUE, cx) {
            return;
        }
        let content = self.content(&text);
        self.submit(
            Submission {
                text,
                content,
                now: false,
                model: self.chosen_model.clone(),
                checkout: self.first_checkout(),
                with_comments: false,
            },
            cx,
        );
    }

    /// Sends the text now (D16), using the runtime's atomic queue and turn handoff.
    pub fn send_now(&mut self, text: String, cx: &mut Context<Self>) {
        if self.refuse_on_subagent(Some(text.clone()), SUBAGENT_CANT_CONTINUE, cx) {
            return;
        }
        let content = self.content(&text);
        self.submit(
            Submission {
                text,
                content,
                now: true,
                model: self.chosen_model.clone(),
                checkout: self.first_checkout(),
                with_comments: false,
            },
            cx,
        );
    }

    fn submit(&mut self, mut submission: Submission, cx: &Context<Self>) {
        if let Some(pending) = &mut self.submissions {
            pending.push_back(submission);
            return;
        }
        self.submissions = Some(VecDeque::new());
        let host = Arc::clone(&self.host);
        let thread = self.thread;
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((roots, options)) = this.read_with(cx, |this, _| {
                    (
                        this.checkout_roots(),
                        [
                            this.agent_options.pending_choice.clone(),
                            this.default_model.pending.clone(),
                        ],
                    )
                }) else {
                    break;
                };
                crate::file_document::flush_saves(&roots, cx).await;
                let runtime = host.runtime().clone();
                let mut prompt = Prompt::new(std::mem::take(&mut submission.content));
                let flush = if submission.with_comments {
                    let Ok((groups, flush)) = this.update(cx, |this, _| {
                        (this.comment_delivery_groups(), this.flush_comment_draft())
                    }) else {
                        break;
                    };
                    prompt = prompt.with_pending_comments(thread, groups);
                    Some(flush)
                } else {
                    None
                };
                let prompt = with_model(prompt, submission.model.take());
                let prompt = match submission.checkout.take() {
                    Some(mode) => prompt.with_checkout(mode),
                    None => prompt,
                };
                let sent = host
                    .spawn(async move {
                        for mut pending in options.into_iter().flatten() {
                            pending.changed().await.ok();
                        }
                        if let Some(flush) = flush
                            && flush.await != Ok(true)
                        {
                            return Err(RuntimeError::PendingCommentWrite);
                        }
                        if submission.now {
                            runtime.send_now(thread, prompt).await
                        } else {
                            runtime.prompt_thread(thread, prompt).await
                        }
                    })
                    .await;
                let next = this.update(cx, |this, cx| {
                    let delivery = CommentDelivery::from_result(&sent);
                    if submission.with_comments {
                        this.finish_comment_delivery(&delivery, cx);
                    }
                    match flatten(sent) {
                        Ok(Sent::Started(handle)) => {
                            this.sent_turn = Some(comment_draft::SentTurn {
                                turn: handle.turn(),
                                text: Some(submission.text.clone()),
                            });
                            this.follow(handle, submission.text, cx);
                        }
                        Ok(Sent::Queued(_)) => this.reload(cx),
                        Err(error) => {
                            if delivery.recorded() {
                                this.reload(cx);
                            } else {
                                this.rejected.push(submission.text);
                            }
                            this.fail(&error, cx);
                        }
                    }
                    let next = this.submissions.as_mut().and_then(VecDeque::pop_front);
                    if next.is_none() {
                        this.submissions = None;
                    }
                    next
                });
                match next {
                    Ok(Some(next)) => submission = next,
                    _ => break,
                }
            }
        })
        .detach();
    }

    fn checkout_roots(&self) -> Vec<PathBuf> {
        self.place
            .iter()
            .flat_map(|place| {
                std::iter::once(&place.root)
                    .chain(place.terminal_members.iter().map(|member| &member.root))
            })
            .cloned()
            .collect()
    }

    /// Forks the thread (L32, "Fork Thread") through the chosen message, or its latest
    /// finished turn if the action is invoked without a message.
    pub fn fork(&mut self, through: Option<MessageId>, cx: &mut Context<Self>) {
        if self.refuse_on_subagent(None, SUBAGENT_CANT_FORK, cx) {
            return;
        }
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let made = self.host.spawn(async move {
            let fork = runtime.fork_thread(thread, through).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: fork.id,
                turn: None,
                failure: None,
            })
        });
        self.await_fork(made, None, String::new(), Vec::new(), cx);
    }

    /// Send to Fork (L39): sends the text to a new fork of the thread, which takes its finished
    /// turns. Without a text, the fork starts empty of new messages, as the reference's.
    pub fn send_to_fork(&mut self, text: Option<String>, cx: &mut Context<Self>) {
        if self.refuse_on_subagent(text.clone(), SUBAGENT_CANT_FORK, cx) {
            return;
        }
        let Some(text) = text else {
            self.fork(None, cx);
            return;
        };
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let prompt = with_model(Prompt::new(self.content(&text)), self.chosen_model.clone());
        let shown = text.clone();
        let made = self.host.spawn(async move {
            let (fork, sent) = runtime.send_to_fork(thread, prompt).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: fork.id,
                turn: sent.started().map(|handle| (handle, shown)),
                failure: None,
            })
        });
        self.await_fork(made, Some(self.draft(text)), String::new(), Vec::new(), cx);
    }

    /// Start Review (L32): opens a fork whose first turn walks through the thread's changes.
    pub fn start_review(&mut self, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let made = self.host.spawn(async move {
            let (fork, sent) = runtime.start_review(thread).await?;
            Ok::<_, RuntimeError>(Forked {
                thread: fork.id,
                turn: sent
                    .started()
                    .map(|handle| (handle, trama_runtime::REVIEW_PROMPT.to_owned())),
                failure: None,
            })
        });
        self.await_fork(
            made,
            None,
            trama_runtime::REVIEW_PROMPT.to_owned(),
            Vec::new(),
            cx,
        );
    }

    fn await_fork(
        &mut self,
        made: tokio::task::JoinHandle<Result<Forked, RuntimeError>>,
        draft: Option<composer::Draft>,
        fallback: String,
        comments: Vec<CommentGroup>,
        cx: &Context<Self>,
    ) {
        let with_comments = !comments.is_empty();
        if with_comments {
            self.begin_comment_delivery(&comments);
        }
        self.forking += 1;
        cx.spawn(async move |this, cx| {
            let made = made.await;
            this.update(cx, |this, cx| {
                this.forking -= 1;
                let delivery = CommentDelivery::from_result(&made);
                let made = match made {
                    Ok(Err(RuntimeError::ForkPrompt {
                        fork,
                        source,
                        retry_text,
                    })) if comments.is_empty() => Ok(Forked {
                        thread: fork,
                        turn: None,
                        failure: Some((
                            draft.unwrap_or_else(|| composer::Draft {
                                text: retry_text.unwrap_or(fallback),
                                attachments: HashMap::new(),
                                model: None,
                                checkout: None,
                            }),
                            source.to_string(),
                        )),
                    }),
                    made => flatten(made).inspect_err(|_| {
                        if !delivery.recorded() {
                            this.rejected.extend(draft.map(|draft| draft.text));
                        }
                    }),
                };
                if with_comments {
                    this.finish_comment_delivery(&delivery, cx);
                }
                match made {
                    Ok(forked) => {
                        this.forks.push_back(forked);
                        cx.emit(ThreadStoreEvent::Forked);
                    }
                    Err(error) => {
                        this.fail(&error, cx);
                        cx.emit(ThreadStoreEvent::ForkFailed);
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The next fork made, for the window to open.
    pub fn take_fork(&mut self) -> Option<Forked> {
        self.forks.pop_front()
    }

    /// Follows the turn that another store's action opened in this thread, as a fork's first
    /// turn, in place of any the store followed.
    pub fn adopt(&mut self, handle: TurnHandle, prompt: String, cx: &mut Context<Self>) {
        self.sent_turn = Some(comment_draft::SentTurn {
            turn: handle.turn(),
            text: Some(prompt.clone()),
        });
        self.follow(handle, prompt, cx);
    }

    pub(crate) fn restore_fork_prompt(
        &mut self,
        draft: composer::Draft,
        error: &str,
        cx: &mut Context<Self>,
    ) {
        self.restore_attachments(draft.attachments);
        self.chosen_model = draft.model;
        if !draft.text.is_empty() {
            self.rejected.push(draft.text);
        }
        self.fail(error, cx);
    }

    /// Cancels the turn shown by this store, even if its handle has already advanced. The
    /// person's message interrupted before the agent answers goes back to the draft (#196).
    pub fn cancel(&mut self) {
        if let (Some(cancel), Some(live)) = (&self.cancel, self.live.last()) {
            if self
                .sent_turn
                .as_ref()
                .is_some_and(|sent| sent.turn == live.turn)
            {
                self.stopped_turn = Some(live.turn);
            }
            cancel.cancel_turn(live.turn);
        }
    }

    pub(crate) fn take_rejected(&mut self) -> Vec<String> {
        std::mem::take(&mut self.rejected)
    }

    pub(crate) fn take_rejected_comments(&mut self) -> VecDeque<CommentGroup> {
        std::mem::take(&mut self.rejected_comments)
    }

    /// Shows the error of the view in the thread, as the store's own.
    pub fn report(&mut self, error: &str, cx: &mut Context<Self>) {
        self.fail(error, cx);
    }

    fn fail(&mut self, error: &str, cx: &mut Context<Self>) {
        tracing::warn!(thread = %self.thread, %error, "the thread could not take the message");
        self.error = Some(error.to_owned());
        cx.notify();
    }

    /// Follows the turn of the handle, in place of any the store followed before.
    fn follow(&mut self, handle: TurnHandle, prompt: String, cx: &mut Context<Self>) {
        let (forward, forwarded) = mpsc::unbounded_channel();
        let (turn, cancellation) = (handle.turn(), handle.cancellation());
        drop(self.host.spawn(read_turn(handle, forward)));
        // A message of comments alone has no text to show until the recorded turn holds it.
        let prompt = if prompt.is_empty() {
            Vec::new()
        } else {
            vec![Piece::User(prompt)]
        };
        self.follow_forwarded(turn, cancellation, prompt, forwarded, cx);
    }

    /// Follows the turn the app runs in the thread for a client of the socket (#139), when the
    /// store follows no turn of its own.
    fn attach(&mut self, cx: &mut Context<Self>) {
        if self.is_running() {
            return;
        }
        // A turn the runtime opened by itself for the agent's background commands (#175); its
        // recorded turn holds the notices.
        if let Some(handle) = self.host.runtime().take_woken_turn(self.thread) {
            self.follow(handle, String::new(), cx);
            return;
        }
        let Some(watch) = self.host.watch(self.thread) else {
            return;
        };
        let (forward, forwarded) = mpsc::unbounded_channel();
        let (turn, cancellation) = (watch.turn, watch.cancellation.clone());
        drop(self.host.spawn(read_watch(watch, forward)));
        // The recorded turn holds the client's prompt.
        self.follow_forwarded(turn, cancellation, Vec::new(), forwarded, cx);
    }

    fn follow_forwarded(
        &mut self,
        turn: TurnId,
        cancellation: TurnCancellation,
        prompt: Vec<Piece>,
        mut forwarded: mpsc::UnboundedReceiver<Forward>,
        cx: &mut Context<Self>,
    ) {
        self.generation += 1;
        let generation = self.generation;
        self.error = None;
        self.notice = None;
        self.live.push(Live::new(turn, prompt));
        self.cancel = Some(cancellation);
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
                if matches!(event, TurnEvent::ImagesNotSent { .. }) {
                    self.notice = Some(IMAGES_NOT_SENT.to_owned());
                }
                if let TurnEvent::NextTurn { next, .. } = &event {
                    self.notice = None;
                    let prompt = pieces(&next.messages);
                    self.sent_turn = prompt
                        .iter()
                        .any(|piece| matches!(piece, Piece::User(_) | Piece::Comments(_)))
                        .then_some(comment_draft::SentTurn {
                            turn: next.turn.id,
                            text: None,
                        });
                    self.live.push(Live::new(next.turn.id, prompt));
                    if self.edit.is_some() {
                        self.stop_all();
                    }
                } else if let Some(live) = self.live.last_mut() {
                    let replies_changed =
                        matches!(event, TurnEvent::Text { .. } | TurnEvent::Retrying { .. });
                    live.apply(event);
                    if replies_changed {
                        self.show_live_replies();
                    }
                }
                if reread {
                    self.reload(cx);
                }
            }
            Forward::Ended => {
                self.cancel = None;
                self.reload(cx);
                self.withdraw_interrupted(cx);
                if self.edit.is_some() {
                    self.send_edit(cx);
                } else {
                    self.attach(cx);
                }
            }
        }
        cx.notify();
    }

    /// Reads the transcript and the queue again. A read already under way reads once more when it
    /// ends. With no turn followed, the live pieces give way to what was recorded.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.reload_highlights(cx);
        self.reload_natives(cx);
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
                        let read = runtime.transcript_with_queue(thread).await?;
                        Ok::<_, RuntimeError>((read, runtime.land_results(thread).await?))
                    })
                    .await;
                let again = this.update(cx, |this, cx| {
                    match flatten(read) {
                        Ok(((transcript, queue), lands)) => {
                            this.refresh_first_checkout(&transcript.turns, cx);
                            this.install(transcript.turns, queue);
                            this.load_default_model(cx);
                            this.load_efforts(cx);
                            this.lands = lands;
                        }
                        Err(error) => {
                            tracing::warn!(%thread, %error, "the thread could not be read");
                        }
                    }
                    cx.notify();
                    let again = std::mem::take(&mut this.reload_again);
                    this.reloading = again;
                    if !again {
                        this.load_context(cx);
                        if let Some(CompactNow::AfterTurn(compaction)) = this.compacting
                            && !this.has_open_turn()
                        {
                            this.compacting = None;
                            this.compact(compaction, cx);
                        }
                    }
                    again
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn install(&mut self, recorded: Vec<TurnRecord>, queue: Vec<QueuedMessage>) {
        let active = self
            .is_running()
            .then(|| self.live.last().map(|live| live.turn))
            .flatten();
        let finished: HashSet<_> = recorded
            .iter()
            .filter(|record| record.turn.state.is_final())
            .map(|record| record.turn.id)
            .collect();
        self.live
            .retain(|live| Some(live.turn) == active || !finished.contains(&live.turn));
        if let Some(record) = recorded.last() {
            let model = &record.turn.model;
            let mut spec = ModelSpec::new(&model.provider_id, &model.model_id);
            spec.effort = model.effort;
            let new_turn = self
                .recorded
                .last()
                .is_none_or(|old| old.turn.id != record.turn.id);
            if new_turn
                && self.chosen_model.as_ref().is_some_and(|chosen| {
                    chosen.provider == spec.provider
                        && chosen.model == spec.model
                        && (chosen.effort.is_none() || chosen.effort == spec.effort)
                })
            {
                self.chosen_model = None;
            }
            self.thread_model = Some(spec);
        } else {
            self.thread_model = None;
        }
        self.index_rail_messages(&recorded);
        // The live turn already supplies its assistant text, even when the DB has recorded it.
        let comments = trama_core::comment_threads(recorded.iter().flat_map(|record| {
            record.messages.iter().filter(move |message| {
                Some(record.turn.id) != active || message.role != Role::Assistant
            })
        }));
        if comments.as_slice() != self.recorded_comment_threads.as_ref() {
            self.recorded_comment_threads = comments.into();
        }
        self.recorded = recorded;
        self.queue = queue;
        self.loaded = true;
        self.show_live_replies();
        self.offer_comment_draft();
    }

    pub(crate) fn load_place(&mut self, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let subagent = self.subagent_parent.is_some();
        let read = self.host.spawn(async move {
            let parent = (
                runtime.fork_parent(thread).await?,
                if subagent {
                    runtime.subagent_session(thread).await?
                } else {
                    None
                },
            );
            let review = runtime.can_start_review(thread).await?;
            let terminal_projects = runtime.terminal_projects(thread).await?;
            let terminal_members = terminal_projects.virtual_members;
            let attached = terminal_projects
                .attached
                .into_iter()
                .map(|member| AttachedProject {
                    alias: member.alias,
                    root: member.root,
                    checkout: member.checkout,
                })
                .collect();
            let attachable = runtime.attachable_projects(thread).await?;
            let checkout = runtime.thread_checkout(thread).await?;
            let isolated = runtime
                .thread_isolation(thread)
                .await?
                .is_some_and(|isolation| isolation.is_live());
            let Some(project) = runtime.thread_project(thread).await? else {
                let place = Place {
                    checkout: checkout.id,
                    root: checkout.root,
                    project: None,
                    branch: None,
                    attached,
                    terminal_members,
                    attachable,
                    can_start_review: review,
                    isolated,
                    new_thread_checkout: trama_runtime::CheckoutMode::Local,
                };
                return Ok::<_, RuntimeError>((place, parent));
            };
            let new_thread_checkout = runtime
                .settings(project.id)
                .await?
                .get(trama_runtime::NEW_THREAD_CHECKOUT_SETTING)?
                .unwrap_or_default();
            let place = Place {
                project: Some(project.name),
                branch: branch(&checkout.root),
                checkout: checkout.id,
                root: checkout.root,
                attached,
                terminal_members,
                attachable,
                can_start_review: review,
                isolated,
                new_thread_checkout,
            };
            Ok((place, parent))
        });
        self.loading_place = Some(cx.spawn(async move |this, cx| {
            let place = read.await;
            this.update(cx, |this, cx| match flatten(place) {
                Ok((place, (fork, session))) => {
                    this.place = Some(place);
                    this.fork_parent = fork;
                    this.subagent_session = session;
                    cx.notify();
                }
                Err(error) => {
                    tracing::warn!(%thread, %error, "the thread's checkout could not be read");
                }
            })
            .ok();
        }));
    }

    /// Reads again the projects "Add Project to Thread" offers, since a project may have been
    /// added to the instance after the place was read.
    pub fn reload_attachable(&mut self, cx: &mut Context<Self>) -> Task<()> {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let read = self
            .host
            .spawn(async move { runtime.attachable_projects(thread).await });
        cx.spawn(async move |this, cx| {
            let read = flatten(read.await);
            this.update(cx, |this, cx| match read {
                Ok(attachable) => {
                    if let Some(place) = this.place.as_mut() {
                        place.attachable = attachable;
                        cx.notify();
                    }
                }
                Err(error) => {
                    tracing::warn!(thread = %this.thread, %error, "the projects could not be read");
                }
            })
            .ok();
        })
    }

    /// Attaches the folder to the thread under its folder's name (#150, "Add Project to Thread");
    /// the place is read again when the runtime tells the attachments changed.
    pub fn attach_project(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let attached = self
            .host
            .spawn(async move { runtime.attach_project(thread, &dir, None).await });
        cx.spawn(async move |this, cx| {
            let attached = flatten(attached.await);
            this.update(cx, |this, cx| {
                if let Err(error) = attached {
                    this.fail(&format!("{ADD_PROJECT_FAILED} {error}"), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Takes the attached project out of the thread ("Removes a project folder from the current
    /// thread.").
    pub fn detach_project(&mut self, alias: String, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        let thread = self.thread;
        let removed = self
            .host
            .spawn(async move { runtime.detach_project(thread, &alias).await });
        cx.spawn(async move |this, cx| {
            let removed = flatten(removed.await);
            this.update(cx, |this, cx| {
                if let Err(error) = removed {
                    this.fail(&error, cx);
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
                let (change, event_thread) = match events.recv().await {
                    Ok(event) => (concerns(&event, thread), other_thread(&event)),
                    Err(RecvError::Lagged(_)) => (Some(Change::All), None),
                    Err(RecvError::Closed) => break,
                };
                let Some(change) = change else {
                    // A known native subagent of the thread changed.
                    let child = this.update(cx, |this, cx| {
                        if event_thread.is_some_and(|changed| this.natives.contains_key(&changed)) {
                            this.reload_natives(cx);
                        }
                    });
                    if child.is_err() {
                        break;
                    }
                    continue;
                };
                let updated = this.update(cx, |this, cx| {
                    if matches!(change, Change::FileRevision | Change::Both | Change::All) {
                        this.file_revisions_changed += 1;
                        cx.notify();
                    }
                    if matches!(change, Change::Requests | Change::Both | Change::All) {
                        this.reload_requests();
                        cx.notify();
                    }
                    if matches!(change, Change::Transcript | Change::Both | Change::All) {
                        this.reload(cx);
                        this.attach(cx);
                    }
                    if matches!(change, Change::Highlights) {
                        this.reload_highlights(cx);
                    }
                    if matches!(change, Change::Place | Change::All) {
                        this.load_place(cx);
                    }
                    if matches!(change, Change::Catalog | Change::All) {
                        this.load_catalog(cx);
                    }
                });
                if updated.is_err() {
                    break;
                }
            }
        })
    }
}

/// The catalog that arrived, with each source still loading kept as the last read listed it: a
/// read again does not empty the selector while a source answers (#237).
fn keep_listed_sources(last: Option<&ModelCatalog>, mut arrived: ModelCatalog) -> ModelCatalog {
    if let Some(last) = last {
        for source in arrived.sources.iter_mut().filter(|source| source.loading) {
            if let Some(listed) = last
                .sources
                .iter()
                .find(|listed| listed.id == source.id && !listed.loading)
            {
                source.clone_from(listed);
            }
        }
    }
    arrived
}

impl Catalog {
    fn apply(&mut self, arrived: ModelCatalog, retrying: bool) {
        if retrying && let Some(listed) = &mut self.read {
            for source in arrived.sources.into_iter().filter(|source| !source.loading) {
                if let Some(slot) = listed.sources.iter_mut().find(|slot| slot.id == source.id) {
                    *slot = source;
                }
            }
        } else {
            self.read = Some(keep_listed_sources(self.read.as_ref(), arrived));
        }
    }
}

/// What of the thread an event of the instance changed.
#[derive(Debug, Clone, Copy)]
enum Change {
    Transcript,
    Requests,
    Both,
    All,
    Highlights,
    FileRevision,
    /// The projects attached to the thread (#150).
    Place,
    /// A provider's key or a provider of the settings (#228): the model selector's catalog.
    Catalog,
}

/// The thread whose native subagent card may have changed.
const fn other_thread(event: &InstanceEvent) -> Option<ThreadId> {
    match event {
        InstanceEvent::ThreadChanged { thread }
        | InstanceEvent::ThreadDeleted { thread }
        | InstanceEvent::TurnStarted { thread, .. }
        | InstanceEvent::TurnEnded { thread, .. }
        | InstanceEvent::StatusChanged { thread, .. } => Some(*thread),
        _ => None,
    }
}

fn concerns(event: &InstanceEvent, thread: ThreadId) -> Option<Change> {
    if *event == InstanceEvent::ProvidersChanged {
        return Some(Change::Catalog);
    }
    let (changed, change) = match event {
        InstanceEvent::ThreadChanged { thread: changed }
        | InstanceEvent::TurnStarted {
            thread: changed, ..
        }
        | InstanceEvent::TurnWaiting {
            thread: changed, ..
        }
        | InstanceEvent::TurnResumed {
            thread: changed, ..
        } => (changed, Change::Transcript),
        InstanceEvent::TurnEnded {
            thread: changed, ..
        } => (changed, Change::Both),
        InstanceEvent::TurnBaseChanged { thread: changed } => (changed, Change::FileRevision),
        InstanceEvent::RequestOpened {
            thread: changed, ..
        }
        | InstanceEvent::RequestClosed {
            thread: changed, ..
        } => (changed, Change::Requests),
        InstanceEvent::HighlightsChanged { thread: changed } => (changed, Change::Highlights),
        InstanceEvent::AttachmentsChanged { thread: changed } => (changed, Change::Place),
        _ => return None,
    };
    (*changed == thread).then_some(change)
}

/// Gives the request the answer of the card's choice; a choice the request does not know answers
/// nothing. Returns the page to open, for a question that asks for one.
fn answer(
    request: &PersonRequest,
    choice: &str,
    content: Option<Map<String, Value>>,
) -> Option<RequestPage> {
    let question = |mode: &ElicitationMode| match (choice, mode) {
        ("open", ElicitationMode::Url { .. }) => Some((
            ElicitationAnswer::Accept(None),
            Some(web_page(mode)?.into()),
        )),
        ("submit", ElicitationMode::Form { .. }) => {
            Some((ElicitationAnswer::Accept(Some(content?)), None))
        }
        ("decline", _) => Some((ElicitationAnswer::Decline, None)),
        ("cancel", _) => Some((ElicitationAnswer::Cancel, None)),
        _ => None,
    };
    match request {
        PersonRequest::Permission(prompt) => {
            let answer = PermissionAnswer::Selected(choice.to_owned());
            if let Err(error) = prompt.answer(answer) {
                tracing::info!(%error, "the permission request took no answer");
            }
            None
        }
        PersonRequest::Confirmation(prompt) if matches!(choice, "allow" | "reject") => {
            prompt.answer(choice == "allow");
            None
        }
        PersonRequest::Elicitation(prompt) => {
            let (answer, page) = question(&prompt.request().mode)?;
            let receipt = prompt.answer_receipt();
            if let Err(error) = prompt.answer(answer) {
                tracing::info!(%error, "the question took no answer");
                return None;
            }
            page.map(|url| RequestPage { url, receipt })
        }
        PersonRequest::McpElicitation(prompt) => {
            let (answer, page) = question(prompt.mode())?;
            let receipt = prompt.answer_receipt();
            if prompt.answer(answer) {
                page.map(|url| RequestPage { url, receipt })
            } else {
                None
            }
        }
        _ => None,
    }
}

/// Reads the turn's events in order, then signals that the handle has finished.
async fn read_turn(mut handle: TurnHandle, forward: mpsc::UnboundedSender<Forward>) {
    while let Some(event) = handle.next_event().await {
        if forward.send(Forward::Event(Box::new(event))).is_err() {
            break;
        }
    }
    if let Err(error) = handle.outcome().await {
        tracing::warn!(%error, "the turn ended with an error");
    }
    let _ = forward.send(Forward::Ended);
}

/// Reads the events of the socket's turn in order, then signals that it ended.
async fn read_watch(mut watch: Watch, forward: mpsc::UnboundedSender<Forward>) {
    while let Some(event) = watch.events.recv().await {
        if forward.send(Forward::Event(Box::new(event))).is_err() {
            return;
        }
    }
    let _ = forward.send(Forward::Ended);
}

/// The result of runtime work started from GPUI, with the task's failure as an error too.
pub(crate) fn flatten<T>(
    result: Result<Result<T, RuntimeError>, tokio::task::JoinError>,
) -> Result<T, String> {
    match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(error) => Err(error.to_string()),
    }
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
