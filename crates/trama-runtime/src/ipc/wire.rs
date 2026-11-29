//! What goes over the app's socket (#139): the methods' params and results, and the serializable
//! form of the turn's events.
//!
//! An event that waits for the person carries the request and a key in place of its prompt: the
//! client rebuilds the prompt, and its answer comes back under the key.

use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use trama_acp::{
    ElicitationAnswer, ElicitationMode, ElicitationRequest, PermissionAnswer, PermissionRequest,
    RequestId,
};
use trama_core::external::ExternalEvent;
use trama_core::{
    CacheEvent, CompactionMethod, FailureCategory, HookNotice, MachineLoad, Message, MessageId,
    QueuedMessage, SettingsChange, Tag, ThreadId, Timestamp, Turn, TurnId,
};
use trama_db::{CheckoutThread, OpenWarning, SyncWarning, TurnRecord};

use super::remote::Remote;
use crate::{
    ConfirmationPrompt, ElicitationPrompt, McpElicitationPrompt, PermissionPrompt, Prompt,
    RuntimeError, TurnEvent, WorkspaceOpened,
};

/// The version of the socket's protocol. Each side refuses the `initialize` of another one.
pub const VERSION: u32 = 1;

/// The names of the methods and notifications.
pub mod method {
    /// Starts the session: [`super::Initialize`] both ways.
    pub const INITIALIZE: &str = "initialize";
    /// Opens the directory as a workspace and starts a thread in it: [`super::Start`] and
    /// [`super::Started`], with the workspace's notes.
    pub const THREAD_START: &str = "thread/start";
    /// The thread the CLI's `--continue` continues: [`super::Last`] and an optional thread.
    pub const THREAD_LAST: &str = "thread/last";
    /// Runs a CLI thread command on the runtime that owns the instance.
    pub const THREAD_OPERATION: &str = "thread/operation";
    /// Sends the prompt to a thread that exists: [`super::Send`] and [`super::SentWire`].
    pub const THREAD_PROMPT: &str = "thread/prompt";
    /// Waits for the thread's pending title requests, by thread id.
    pub const THREAD_WAIT_TITLE: &str = "thread/wait-title";
    /// A notification that cancels the turn under way: [`super::Cancel`].
    pub const TURN_CANCEL: &str = "turn/cancel";
    /// A notification with the person's answer to a request: [`super::Answered`].
    pub const REQUEST_ANSWER: &str = "request/answer";
    /// A notification from the app when a request no longer waits for an answer.
    pub const REQUEST_CLOSED: &str = "request/closed";
    /// A notification from the app with an event of a turn: [`super::EventNote`].
    pub const TURN_EVENT: &str = "turn/event";
    /// A notification from the app with how a turn ended: [`super::EndedNote`].
    pub const TURN_ENDED: &str = "turn/ended";
    /// A notification from a runtime of its own with a request that waits for the person, for the
    /// app to show and answer (#138): [`super::PublishedNote`].
    pub const REQUEST_PUBLISH: &str = "request/publish";
    /// A notification from a runtime of its own when a request it published no longer waits:
    /// [`super::UnpublishedNote`].
    pub const REQUEST_UNPUBLISH: &str = "request/unpublish";
    /// A notification from the app with the person's answer to a published request:
    /// [`super::Answered`].
    pub const PUBLISHED_ANSWER: &str = "request/published-answer";
    /// The runtime that owns a published request rules on the app's answer.
    pub const PUBLISHED_ANSWER_RESULT: &str = "request/published-answer-result";
}

/// The JSON-RPC error codes of the socket, besides the standard ones.
pub mod code {
    use super::ErrorKind;

    /// The `initialize` is of another version.
    pub const PROTOCOL_MISMATCH: i64 = -32001;
    /// The runtime failed the request.
    pub const FAILED: i64 = -32010;
    /// The runtime refused the request as a usage error.
    pub const USAGE: i64 = -32011;
    /// A hook refused the prompt.
    pub const BLOCKED: i64 = -32012;

    /// The code of a runtime error of the kind.
    pub const fn of(kind: ErrorKind) -> i64 {
        match kind {
            ErrorKind::Failed => FAILED,
            ErrorKind::Usage => USAGE,
            ErrorKind::Blocked => BLOCKED,
        }
    }

    /// The kind of runtime error of the code; none for a protocol error.
    pub const fn kind(code: i64) -> Option<ErrorKind> {
        match code {
            FAILED => Some(ErrorKind::Failed),
            USAGE => Some(ErrorKind::Usage),
            BLOCKED => Some(ErrorKind::Blocked),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Initialize {
    pub version: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Start {
    pub dir: PathBuf,
    /// The CLI's `--only-here`: a member of a virtual workspace works alone.
    pub only_here: bool,
    pub prompt: Prompt,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Started {
    pub thread: ThreadId,
    pub turn: TurnId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThreadStarted {
    #[serde(flatten)]
    pub started: Started,
    pub workspace: WorkspaceNotes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Last {
    pub dir: PathBuf,
    pub only_here: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Send {
    pub thread: ThreadId,
    pub prompt: Prompt,
    /// Send now (D16): cancel the open turn and run one with the queue and the prompt.
    pub now: bool,
}

/// What the prompt sent to a thread did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SentWire {
    Started(Started),
    Queued(QueuedMessage),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cancel {
    /// The first turn of the handle the app follows for the connection.
    pub handle: TurnId,
    /// The turn under way, which the cancel is for.
    pub turn: TurnId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answered {
    pub key: u64,
    pub answer: Answer,
}

/// The person's answer to a request, by its kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Answer {
    Permission {
        answer: PermissionAnswer,
    },
    /// An agent's or an MCP server's question.
    Elicitation {
        answer: ElicitationAnswer,
    },
    Confirmation {
        allow: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EventNote {
    /// The first turn of the handle: the events of the turns the queue opens after it come under
    /// it too.
    pub handle: TurnId,
    pub event: WireEvent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EndedNote {
    pub handle: TurnId,
    pub outcome: Result<Turn, WireError>,
}

/// A request that waits for the person in a runtime of its own, for the app to show (#138). The
/// event is one of the requests', under the same key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PublishedNote {
    pub key: u64,
    pub thread: ThreadId,
    pub turn: TurnId,
    pub event: WireEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UnpublishedNote {
    pub key: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AnswerResult {
    pub key: u64,
    pub accepted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosedNote {
    pub handle: TurnId,
    pub key: u64,
}

/// Why the runtime refused or failed a request, as the CLI tells it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// A usage error, such as a provider that does not exist.
    Usage,
    /// A hook refused the prompt.
    Blocked,
    /// Anything else.
    Failed,
}

/// A runtime error as the socket carries it: its text and its kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireError {
    pub message: String,
    pub kind: ErrorKind,
}

/// A thread command the CLI can run locally or through the app's socket.
#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "operation", rename_all = "snake_case")]
pub enum ThreadOperation {
    Archive {
        thread: ThreadId,
    },
    Unarchive {
        thread: ThreadId,
    },
    Delete {
        thread: ThreadId,
        discard: bool,
    },
    Rename {
        thread: ThreadId,
        title: String,
    },
    Tags {
        thread: ThreadId,
    },
    Fork {
        thread: ThreadId,
        through: Option<MessageId>,
    },
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThreadOperationResult {
    Archived(Vec<String>),
    Unarchived(Vec<String>),
    Deleted,
    Renamed,
    Tags(Vec<Tag>),
    Forked(ThreadId),
}

impl crate::Runtime {
    /// Applies a CLI thread command with the same behavior on both sides of the socket.
    pub async fn thread_operation(
        &self,
        operation: ThreadOperation,
    ) -> Result<ThreadOperationResult, RuntimeError> {
        Ok(match operation {
            ThreadOperation::Archive { thread } => {
                ThreadOperationResult::Archived(self.archive_thread(thread).await?)
            }
            ThreadOperation::Unarchive { thread } => {
                ThreadOperationResult::Unarchived(self.unarchive_thread(thread).await?)
            }
            ThreadOperation::Delete { thread, discard } => {
                self.delete_thread_with(thread, discard).await?;
                ThreadOperationResult::Deleted
            }
            ThreadOperation::Rename { thread, title } => {
                self.rename_thread(thread, title).await?;
                ThreadOperationResult::Renamed
            }
            ThreadOperation::Tags { thread } => {
                let tags = self
                    .inner
                    .db
                    .run(move |db| db.tags_for_thread(thread))
                    .await?;
                ThreadOperationResult::Tags(tags)
            }
            ThreadOperation::Fork { thread, through } => {
                ThreadOperationResult::Forked(self.fork_thread(thread, through).await?.id)
            }
        })
    }
}

impl From<&RuntimeError> for WireError {
    fn from(error: &RuntimeError) -> Self {
        let kind = match error {
            RuntimeError::PromptBlocked { .. } | RuntimeError::ExpansionRefused { .. } => {
                ErrorKind::Blocked
            }
            RuntimeError::App { kind, .. } => *kind,
            RuntimeError::UnmergedWork { .. } | RuntimeError::IsolationRefused { .. } => {
                ErrorKind::Usage
            }
            error if error.is_usage() => ErrorKind::Usage,
            _ => ErrorKind::Failed,
        };
        Self {
            message: error.to_string(),
            kind,
        }
    }
}

impl From<WireError> for RuntimeError {
    fn from(error: WireError) -> Self {
        Self::App {
            message: error.message,
            kind: error.kind,
        }
    }
}

/// What the person needs to know about the workspace a thread started in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceNotes {
    /// The directory, when it became a new workspace (H29).
    pub created: Option<PathBuf>,
    /// The directories whose checkout marker could not be written, with the reason.
    pub markers_not_written: Vec<(PathBuf, String)>,
    /// The warnings about the virtual workspace's members.
    pub members: Vec<String>,
}

impl From<&WorkspaceOpened> for WorkspaceNotes {
    fn from(opened: &WorkspaceOpened) -> Self {
        Self {
            created: opened.created.then(|| opened.opened.checkout.root.clone()),
            markers_not_written: opened
                .opened
                .warnings
                .iter()
                .map(|warning| match warning {
                    OpenWarning::MarkerNotWritten { dir, reason } => (dir.clone(), reason.clone()),
                })
                .collect(),
            members: opened
                .member_warnings
                .iter()
                .map(ToString::to_string)
                .collect(),
        }
    }
}

/// Declares the wire form of the events that carry plain data, as they are, with the conversions
/// both ways.
macro_rules! wire_events {
    (
        fields { $( $variant:ident { $( $field:ident : $ty:ty ),* $(,)? } ),* $(,)? }
        values { $( $tuple:ident ( $value:ty ) ),* $(,)? }
        units { $( $unit:ident ),* $(,)? }
    ) => {
        /// A turn's event as the socket carries it.
        #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(tag = "kind", content = "data", rename_all = "snake_case")]
        pub enum WireEvent {
            $( $variant { $( $field: $ty ),* }, )*
            $( $tuple($value), )*
            $( $unit, )*
            /// The agent's permission request, answered under the key.
            Permission { key: u64, request: PermissionRequest },
            /// The agent's question, answered under the key.
            Elicitation { key: u64, request: ElicitationRequest },
            /// An MCP server's question, answered under the key.
            McpElicitation {
                key: u64,
                server: String,
                message: String,
                mode: ElicitationMode,
            },
            /// A tool of the Trama asks before it runs, answered under the key.
            Confirmation {
                key: u64,
                tool: String,
                question: String,
                english_question: String,
            },
        }

        /// The wire form of an event that carries plain data; a request comes back as it is.
        fn plain(event: TurnEvent) -> Result<Option<WireEvent>, Box<crate::PersonRequest>> {
            match event {
                $( TurnEvent::$variant { $( $field ),* } => Ok(Some(WireEvent::$variant { $( $field ),* })), )*
                $( TurnEvent::$tuple(value) => Ok(Some(WireEvent::$tuple(value))), )*
                $( TurnEvent::$unit => Ok(Some(WireEvent::$unit)), )*
                TurnEvent::ToolFinished { .. } => Ok(None),
                TurnEvent::Permission(prompt) => Err(Box::new(crate::PersonRequest::Permission(Box::new(prompt)))),
                TurnEvent::Elicitation(prompt) => Err(Box::new(crate::PersonRequest::Elicitation(Box::new(prompt)))),
                TurnEvent::McpElicitation(prompt) => Err(Box::new(crate::PersonRequest::McpElicitation(prompt))),
                TurnEvent::Confirmation(prompt) => Err(Box::new(crate::PersonRequest::Confirmation(prompt))),
            }
        }

        /// The event of the wire form, with each request's prompt answering through `answers`.
        fn rebuilt(wire: WireEvent, remote: impl FnOnce(u64) -> Remote) -> TurnEvent {
            match wire {
                $( WireEvent::$variant { $( $field ),* } => TurnEvent::$variant { $( $field ),* }, )*
                $( WireEvent::$tuple(value) => TurnEvent::$tuple(value), )*
                $( WireEvent::$unit => TurnEvent::$unit, )*
                WireEvent::Permission { key, request } => TurnEvent::Permission(
                    PermissionPrompt::remote(request, remote(key)),
                ),
                WireEvent::Elicitation { key, request } => TurnEvent::Elicitation(
                    ElicitationPrompt::remote(request, remote(key)),
                ),
                WireEvent::McpElicitation { key, server, message, mode } => TurnEvent::McpElicitation(
                    McpElicitationPrompt::remote(server, message, mode, remote(key)),
                ),
                WireEvent::Confirmation { key, tool, question, english_question } => TurnEvent::Confirmation(
                    ConfirmationPrompt::remote(tool, question, english_question, remote(key)),
                ),
            }
        }
    };
}

wire_events! {
    fields {
        Text { index: usize, text: String },
        Thinking { index: usize, text: String },
        ToolStarted { id: String, name: String, summary: String },
        Retrying { attempt: u32, wait: Duration, category: FailureCategory, message: String },
        QueueRead { messages: Vec<Message> },
        TerminalUpdates { message: Message },
        Waiting { resume_at: Timestamp },
        RepeatedToolCall { name: String },
        ToolLoopStopped { name: String },
        Compacted { method: CompactionMethod },
        CompactionFailed { message: String },
        JevFallback { message: String },
        ElicitationComplete { elicitation_id: String },
        ChildStarted { thread: ThreadId, parent: ThreadId, title: Option<String> },
        Child { thread: ThreadId, event: ExternalEvent },
        NextTurn { ended: Turn, next: Box<TurnRecord> },
        Synced { warnings: Vec<SyncWarning> },
        SyncFailed { message: String },
        SettingsRejected { problems: Vec<String> },
        HooksLeftOut { problems: Vec<String> },
        McpServersLeftOut { problems: Vec<String> },
        SecretWithheld { warning: String },
        EnvironmentNotice { notice: String },
        CheckoutThreads { threads: Vec<CheckoutThread> },
        IsolationNotice { notice: String },
        ImagesNotSent { count: usize },
    }
    values {
        External(ExternalEvent),
        Withdrawn(RequestId),
        Hook(HookNotice),
        SettingsChanged(SettingsChange),
        CacheBreak(CacheEvent),
        MachineLoad(MachineLoad),
    }
    units { Resumed }
}

impl WireEvent {
    /// The wire form of the event. A request gets the next key from `key` and goes, with it, to
    /// `keep`, so the answer that comes back under the key reaches it.
    /// Tool completion is consumed by the transcript locally, including for turns started over IPC.
    pub(crate) fn of(
        event: TurnEvent,
        key: impl FnOnce() -> u64,
        keep: impl FnOnce(u64, crate::PersonRequest),
    ) -> Option<Self> {
        let request = match plain(event) {
            Ok(wire) => return wire,
            Err(request) => request,
        };
        let key = key();
        let wire = Self::for_request(&request, key);
        keep(key, *request);
        Some(wire)
    }

    pub(crate) fn for_request(request: &crate::PersonRequest, key: u64) -> Self {
        match request {
            crate::PersonRequest::Permission(prompt) => Self::Permission {
                key,
                request: prompt.request().clone(),
            },
            crate::PersonRequest::Elicitation(prompt) => Self::Elicitation {
                key,
                request: prompt.request().clone(),
            },
            crate::PersonRequest::McpElicitation(prompt) => Self::McpElicitation {
                key,
                server: prompt.server().to_owned(),
                message: prompt.message().to_owned(),
                mode: prompt.mode().clone(),
            },
            crate::PersonRequest::Confirmation(prompt) => Self::Confirmation {
                key,
                tool: prompt.tool().to_owned(),
                question: prompt.question().to_owned(),
                english_question: prompt.question_in_english().to_owned(),
            },
        }
    }

    /// The event, with each request's prompt answering to the app through `answers`.
    pub(crate) fn into_event(self, remote: impl FnOnce(u64) -> Remote) -> TurnEvent {
        rebuilt(self, remote)
    }
}

/// Answers the request with the person's answer; false when it no longer waited for one or the
/// answer is of another kind.
pub(crate) fn answer(request: &crate::PersonRequest, answer: Answer) -> bool {
    match (request, answer) {
        (crate::PersonRequest::Permission(prompt), Answer::Permission { answer }) => {
            prompt.answer(answer).is_ok()
        }
        (crate::PersonRequest::Elicitation(prompt), Answer::Elicitation { answer }) => {
            prompt.answer(answer).is_ok()
        }
        (crate::PersonRequest::McpElicitation(prompt), Answer::Elicitation { answer }) => {
            prompt.answer(answer)
        }
        (crate::PersonRequest::Confirmation(prompt), Answer::Confirmation { allow }) => {
            prompt.answer(allow)
        }
        _ => false,
    }
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
