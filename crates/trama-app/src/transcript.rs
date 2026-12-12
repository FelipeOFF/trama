//! What the transcript shows (L17, image 3).
//!
//! The messages of the person, the agent's prose, its thinking folded and its actions grouped in
//! one line, such as "Ran 2 commands, thought", that opens on a click.
//!
//! The thread is read into [`Piece`]s, one list per turn, from the recorded transcript or from the
//! events of the live turn. [`entries`] groups them, and [`Document`] lays the entries out as the
//! text of the read-only part of the transcript, with the lines the view swaps for blocks.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

use trama_core::comment::without_replies;
use trama_core::external::{
    ExternalBlock, ExternalContent, MessageKind, SessionId, SessionState, ToolKind,
};
use trama_core::{
    CommentGroup, Comments, ContentBlock, LandOutcome, LandReport, Message, MessageId, Reasoning,
    Role, ThreadId, TurnState,
};
pub(crate) use trama_runtime::is_context_notice as is_notice;

/// One piece of a turn, in the order it happened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// A message of the person.
    User(String),
    /// The comments a message of the person delivered (#177).
    Comments(Comments),
    /// Sets the persisted message for the pieces that follow.
    MessageBoundary(MessageId),
    /// A prompt of the person that opened its turn, which the person can edit in place (L17).
    Prompt { text: String, message: MessageId },
    /// Prose of the agent, in markdown.
    Text(String),
    /// The model's thinking.
    Thinking(String),
    /// A tool the agent called: its call id, the tool and what it works on.
    Tool {
        id: String,
        name: String,
        title: String,
    },
    /// What a tool call gave back, and how long it ran when the turn recorded it (#137).
    Output {
        id: String,
        content: String,
        failed: bool,
        duration_ms: Option<u64>,
    },
    /// The `<land-result>` of a land thread the Merge button opened (#153).
    Land(LandReport),
    /// What the agent that started a subagent sent it (#169), shown only in the subagent's thread.
    Delegated {
        text: String,
        recipient: Option<SessionId>,
    },
    /// A subagent the agent started in the turn (#169), as the reference's `subagent-activity`.
    Subagent(SubagentCard),
    /// What another agent sent the thread with `send_agent_message` (#187), without its tag.
    AgentMessage(String),
    /// A `<terminal-notification>` the agent received (#175): what the transcript says of it, as
    /// the reference's "Background terminal exited with code 0: npm test".
    TerminalUpdate { id: String, summary: String },
    /// A `<subagent-completion>` a native subagent sent its parent (#184): what the transcript
    /// says of it, such as "Subthread completed".
    SubagentReport { id: String, summary: String },
}

/// A subagent of the turn (#169): which one, its title and its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentCard {
    pub key: SubagentKey,
    pub title: String,
    pub state: SubagentState,
}

/// Which subagent a card is: the external agent's, by its session (#169), or a native one of the
/// Trama agent, by its own thread (#184).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum SubagentKey {
    Session(SessionId),
    Thread(ThreadId),
}

impl std::fmt::Display for SubagentKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Session(session) => write!(f, "{session}"),
            Self::Thread(thread) => write!(f, "{thread}"),
        }
    }
}

/// The child a `spawn_subthread` result names and whether its start failed (#184), by the
/// runtime's reading of the result, also when the child waits for a slot (#186); `None` for any
/// other output.
pub fn spawned_child(content: &str) -> Option<(ThreadId, bool)> {
    let (thread, status) = trama_runtime::spawn_result(content)?;
    Some((
        thread,
        matches!(status, trama_runtime::SpawnStatus::StartFailed(_)),
    ))
}

/// The card of a native subagent as its thread stands now (#184).
pub const fn native_card_state(native: &trama_runtime::NativeSubagent) -> SubagentState {
    // Every turn of the child that waits for a slot shows "Queued", not only the first.
    if native.queued {
        return SubagentState::Queued;
    }
    match native.status {
        trama_core::ThreadStatus::Running => SubagentState::Running,
        trama_core::ThreadStatus::Failed => SubagentState::Failed,
        trama_core::ThreadStatus::Idle if !native.started => SubagentState::Queued,
        trama_core::ThreadStatus::Idle if native.stopped => SubagentState::Stopped,
        trama_core::ThreadStatus::Idle => SubagentState::Done,
    }
}

/// The state a subagent's card shows, as the reference's "Queued", "Running", "Failed" and
/// "Stopped"; one that finished its work shows none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubagentState {
    Queued,
    Running,
    Done,
    Failed,
    Stopped,
}

impl SubagentState {
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::Queued => Some("Queued"),
            Self::Running => Some("Running"),
            Self::Failed => Some("Failed"),
            Self::Stopped => Some("Stopped"),
            Self::Done => None,
        }
    }

    /// The name in the card's debug selector.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running => "running",
            Self::Done => "done",
            Self::Failed => "failed",
            Self::Stopped => "stopped",
        }
    }

    /// The session state the card was read with, before the turn settles it.
    pub const fn session(self) -> Option<SessionState> {
        match self {
            Self::Queued => None,
            Self::Running => Some(SessionState::Running),
            Self::Done => Some(SessionState::Idle),
            Self::Stopped => Some(SessionState::Stopped),
            Self::Failed => Some(SessionState::Failed),
        }
    }

    /// Whether "Stop Subagent" can stop it.
    pub const fn stoppable(self) -> bool {
        matches!(self, Self::Queued | Self::Running)
    }
}

/// The state of a subagent's card, from what its session reported and the turn's state.
///
/// A turn that ended without its subagent done left it stopped, or failed with it.
pub const fn card_state(session: Option<SessionState>, turn: &TurnState) -> SubagentState {
    match session {
        Some(SessionState::Idle) => return SubagentState::Done,
        Some(SessionState::Stopped) => return SubagentState::Stopped,
        Some(SessionState::Failed) => return SubagentState::Failed,
        _ => {}
    }
    match turn {
        TurnState::Failed { .. } => SubagentState::Failed,
        state if state.is_final() => SubagentState::Stopped,
        _ => match session {
            Some(SessionState::Running | SessionState::RequiresAction) => SubagentState::Running,
            _ => SubagentState::Queued,
        },
    }
}

/// What a subagent with no title is called.
pub const UNTITLED_SUBAGENT: &str = "Subagent";

/// The pieces of the recorded messages of one turn. The notices the runtime adds for the agent,
/// such as the `<checkout-path>` block, are left out.
///
/// A message of the person before the turn's first reply is a [`Piece::Prompt`]:
/// one of the prompts that opened the turn, which the runtime can edit.
pub fn pieces<'a>(messages: impl IntoIterator<Item = &'a Message>) -> Vec<Piece> {
    message_pieces(messages, false)
}

pub(crate) fn recorded_pieces(messages: &[Message]) -> Vec<Piece> {
    message_pieces(messages, true)
}

fn message_pieces<'a>(messages: impl IntoIterator<Item = &'a Message>, locate: bool) -> Vec<Piece> {
    let mut opening = true;
    let mut found = Vec::new();
    for message in messages {
        opening &= message.role == Role::User;
        let shown: Vec<_> =
            content_pieces(message.role, &message.content, Some(message.id)).collect();
        if shown.is_empty() {
            continue;
        }
        if locate {
            found.push(Piece::MessageBoundary(message.id));
        }
        if opening && shown.iter().all(|piece| matches!(piece, Piece::User(_))) {
            let text = shown
                .iter()
                .filter_map(|piece| match piece {
                    Piece::User(text) => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n");
            found.push(Piece::Prompt {
                text,
                message: message.id,
            });
        } else {
            found.extend(shown);
        }
    }
    found
}

impl Piece {
    /// The piece, as the person can no longer edit it, such as a message the queue delivered in
    /// the middle of a turn.
    #[must_use]
    pub fn fixed(self) -> Self {
        match self {
            Self::Prompt { text, .. } => Self::User(text),
            piece => piece,
        }
    }
}

pub(crate) fn content_pieces(
    role: Role,
    content: &[ContentBlock],
    message: Option<MessageId>,
) -> impl Iterator<Item = Piece> {
    content.iter().enumerate().flat_map(move |(index, block)| {
        let piece = block_piece(role, block, message, index);
        let spawned = match (role, block) {
            (Role::Assistant, ContentBlock::External(ExternalBlock::ToolCall(call))) => {
                spawn_output(call)
            }
            _ => None,
        };
        piece.into_iter().chain(spawned)
    })
}

/// The output of an imported `spawn_subthread` card that names a child of the Trama (#195), so
/// the store shows the child's card after it, as after a native one.
fn spawn_output(call: &trama_core::external::ExternalToolCall) -> Option<Piece> {
    if call.name.as_deref() != Some(trama_runtime::SPAWN_SUBTHREAD) {
        return None;
    }
    let content = call.raw_output.as_ref()?.as_str()?;
    let (_, failed) = spawned_child(content)?;
    Some(Piece::Output {
        id: call.tool_call_id.as_str().to_owned(),
        content: content.to_owned(),
        failed,
        duration_ms: None,
    })
}

fn block_piece(
    role: Role,
    block: &ContentBlock,
    message: Option<MessageId>,
    index: usize,
) -> Option<Piece> {
    match (role, block) {
        (Role::User, ContentBlock::Text { text }) => user_text(text, message, index),
        (Role::User, ContentBlock::Image(image)) => {
            Some(Piece::User(crate::composer::image_line(&image.asset)))
        }
        (Role::User, ContentBlock::Comments(comments)) => Some(Piece::Comments(comments.clone())),
        (Role::User, ContentBlock::Attachment(attachment)) => {
            let id = crate::composer::recorded_attachment_id(message?, index);
            Some(Piece::User(crate::composer::attachment_line(
                &id, attachment,
            )))
        }
        (Role::Assistant, ContentBlock::Text { text }) => Some(Piece::Text(text.clone())),
        (Role::Assistant, ContentBlock::Thinking(reasoning)) => {
            Some(Piece::Thinking(thinking_text(reasoning)))
        }
        (Role::Assistant, ContentBlock::ToolUse { id, name, input }) => Some(Piece::Tool {
            id: id.clone(),
            name: name.clone(),
            title: tool_title(name, input),
        }),
        (
            _,
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            },
        ) => Some(Piece::Output {
            id: tool_use_id.clone(),
            content: content.clone(),
            failed: *is_error,
            duration_ms: None,
        }),
        (Role::Assistant, ContentBlock::External(block)) => external_piece(block),
        _ => None,
    }
}

/// A text of the person's side: a background command's notice (#175) or a native subagent's
/// report (#184) as one line, another agent's message (#187) beside the agent, nothing for
/// another notice for the agent, or the text itself.
pub(crate) fn user_text(text: &str, message: Option<MessageId>, index: usize) -> Option<Piece> {
    let at = || message.map_or_else(String::new, |message| message.to_string());
    if let Some((_, body)) = trama_runtime::agent_message(text) {
        return Some(Piece::AgentMessage(body.to_owned()));
    }
    if let Some(summary) = trama_runtime::subagent_update(text) {
        return Some(Piece::SubagentReport {
            id: format!("subagent-report-{}-{index}", at()),
            summary: summary.to_owned(),
        });
    }
    if let Some(summary) = trama_runtime::terminal_update(text) {
        return Some(Piece::TerminalUpdate {
            id: format!("terminal-update-{}-{index}", at()),
            summary,
        });
    }
    (!is_notice(text)).then(|| Piece::User(text.to_owned()))
}

fn external_text(content: &[ExternalContent]) -> String {
    content
        .iter()
        .filter_map(|content| match content {
            ExternalContent::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

fn external_piece(block: &ExternalBlock) -> Option<Piece> {
    match block {
        ExternalBlock::Message(message) => {
            let text = external_text(&message.content);
            match message.kind {
                MessageKind::Agent => Some(Piece::Text(text)),
                MessageKind::Thought => Some(Piece::Thinking(text)),
                // A thread's prompt is already recorded in its turn; a subagent's came from the
                // agent that started it (#169).
                MessageKind::User => Some(Piece::Delegated {
                    text,
                    recipient: None,
                }),
            }
        }
        // The other session's message: in a subagent's thread, what its parent sent it (#169).
        ExternalBlock::SessionMessage(message) => Some(Piece::Delegated {
            text: external_text(&message.content),
            recipient: message.recipient_session_id.clone(),
        }),
        ExternalBlock::Subagent(subagent) => Some(Piece::Subagent(SubagentCard {
            key: SubagentKey::Session(subagent.session_id.clone()),
            title: subagent
                .title
                .clone()
                .unwrap_or_else(|| UNTITLED_SUBAGENT.to_owned()),
            // The store settles the state with the turn's (`card_state`).
            state: card_state(subagent.state, &TurnState::Streaming),
        })),
        ExternalBlock::ToolCall(call) => {
            let name = match call.kind {
                ToolKind::Execute => "terminal",
                ToolKind::Read => "read_file",
                ToolKind::Edit => "edit_file",
                ToolKind::Search => "grep",
                _ => call.name.as_deref().unwrap_or("tool"),
            };
            let id = call.tool_call_id.as_str().to_owned();
            Some(Piece::Tool {
                title: call.title.clone().unwrap_or_else(|| name.to_owned()),
                name: name.to_owned(),
                id,
            })
        }
        _ => None,
    }
}

fn thinking_text(reasoning: &Reasoning) -> String {
    match reasoning {
        Reasoning::Plain { thinking }
        | Reasoning::Anthropic { thinking, .. }
        | Reasoning::Gemini { thinking, .. } => thinking.clone(),
        Reasoning::Responses { summary, .. } => summary.join("\n\n"),
        Reasoning::AnthropicRedacted { .. } => String::new(),
    }
}

/// What a tool call works on, from its input: the command, the path or the pattern.
pub fn tool_title(name: &str, input: &serde_json::Value) -> String {
    ["command", "path", "pattern", "query", "url"]
        .iter()
        .find_map(|key| input.get(key).and_then(serde_json::Value::as_str))
        .map_or_else(|| name.to_owned(), str::to_owned)
}

/// What kind of action a tool call is, for the summary of its group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActionKind {
    Command,
    Read,
    Edit,
    Search,
    List,
    /// A `<terminal-notification>` the agent received (#175).
    TerminalUpdate,
    /// A `<subagent-completion>` the agent received (#184).
    SubagentReport,
    Other,
}

impl ActionKind {
    pub fn of(tool: &str) -> Self {
        match tool {
            "terminal" => Self::Command,
            "read_file" => Self::Read,
            "edit_file" | "apply_patch" => Self::Edit,
            "grep" => Self::Search,
            "list_directory" => Self::List,
            _ => Self::Other,
        }
    }

    /// The words of the summary: the verb, one, and many.
    const fn words(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Command => ("ran", "a command", "commands"),
            Self::Read => ("read", "a file", "files"),
            Self::Edit => ("edited", "a file", "files"),
            Self::Search => ("searched", "once", "times"),
            Self::List => ("listed", "a directory", "directories"),
            Self::TerminalUpdate => ("received", "a terminal update", "terminal updates"),
            Self::SubagentReport => ("received", "a subthread report", "subthread reports"),
            Self::Other => ("used", "a tool", "tools"),
        }
    }
}

/// One tool call of a group of actions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Action {
    pub id: String,
    pub kind: ActionKind,
    pub tool: String,
    /// What it works on, such as the command.
    pub title: String,
    /// What it gave back, once it ended.
    pub output: Option<String>,
    pub failed: bool,
    /// How long it ran, in milliseconds, once the turn recorded it (#137).
    pub duration_ms: Option<u64>,
}

/// One entry of the transcript.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    User(String),
    /// A prompt of the person that opened a turn, which the person can edit in place.
    Prompt {
        text: String,
        message: MessageId,
    },
    Prose(String),
    /// Thinking alone between two pieces of prose, shown as "Thinking".
    Thinking {
        key: String,
        text: String,
    },
    /// Tool calls, and the thinking among them, between two pieces of prose.
    Actions {
        key: String,
        summary: String,
        actions: Vec<Action>,
        thinking: Vec<String>,
    },
    /// The result of a land thread (#153).
    Land(LandReport),
    /// The comments a message of the person delivered (#177), as the reference's "1 comment",
    /// which opens on a click. The person's avatar sits beside it when the message has no text.
    Comments {
        key: String,
        comments: Comments,
        avatar: bool,
    },
    /// What the agent that started the subagent sent it (#169).
    Delegated(String),
    /// A subagent of the turn (#169).
    Subagent(SubagentCard),
}

impl Entry {
    /// The key that keeps whether the person opened the entry; prose and messages have none.
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Thinking { key, .. } | Self::Actions { key, .. } | Self::Comments { key, .. } => {
                Some(key)
            }
            Self::User(_)
            | Self::Prompt { .. }
            | Self::Prose(_)
            | Self::Land(_)
            | Self::Delegated(_)
            | Self::Subagent(_) => None,
        }
    }
}

/// The entries of the turns, in order. Each group of tool calls and thinking between two pieces of
/// prose becomes one entry, keyed by the turn and its place in it.
pub fn entries(turns: &[Vec<Piece>]) -> Vec<Entry> {
    located_entries(turns)
        .into_iter()
        .map(|(entry, _)| entry)
        .collect()
}

type LocatedEntry = (Entry, Option<MessageId>);

pub(crate) fn located_entries(turns: &[Vec<Piece>]) -> Vec<LocatedEntry> {
    let mut entries = Vec::new();
    let mut run = Run::default();
    for (turn, pieces) in turns.iter().enumerate() {
        let mut groups = 0;
        let mut message = None;
        for piece in pieces {
            if let Piece::MessageBoundary(id) = piece {
                message = Some(*id);
                continue;
            }
            if let Some(mut entry) = run.piece(piece, message, &mut entries) {
                run.flush(turn, &mut groups, &mut entries);
                if let Entry::Comments { key, avatar, .. } = &mut entry {
                    *key = message.map_or_else(
                        || format!("comments-{turn}"),
                        |message| format!("comments-{message}"),
                    );
                    *avatar = !matches!(
                        entries.last(),
                        Some((Entry::User(_) | Entry::Prompt { .. }, shown)) if *shown == message
                    );
                }
                entries.push((entry, message));
            }
        }
        run.flush(turn, &mut groups, &mut entries);
    }
    entries
}

/// What a tool call gave back, for the action of its call.
struct Ended<'a> {
    id: &'a str,
    content: &'a str,
    failed: bool,
    duration_ms: Option<u64>,
}

impl Ended<'_> {
    fn apply(&self, action: &mut Action) {
        action.output = Some(self.content.to_owned());
        action.failed = self.failed;
        action.duration_ms = self.duration_ms;
    }
}

fn attach_output(
    run: &mut Run,
    entries: &mut [LocatedEntry],
    ended: &Ended<'_>,
    message: Option<MessageId>,
) {
    let action = if let Some(action) = run.actions.iter_mut().find(|action| action.id == ended.id) {
        run.message = message;
        Some(action)
    } else {
        entries
            .iter_mut()
            .rev()
            .find_map(|(entry, _)| match entry {
                Entry::Actions { actions, .. } => Some(actions),
                _ => None,
            })
            .and_then(|actions| actions.iter_mut().find(|action| action.id == ended.id))
    };
    let Some(action) = action else { return };
    ended.apply(action);
    if action.kind == ActionKind::Command
        && let Some(handle) = retained_handle(ended.content)
    {
        run.terminal_outputs.insert(handle.to_owned());
    }
    if action.tool == READ_TOOL_OUTPUT
        && let Some(title) = page_title(ended.content, &run.terminal_outputs)
    {
        action.title = title;
    }
}

/// The tool that reads a page of a retained output.
const READ_TOOL_OUTPUT: &str = "read_tool_output";

/// What a page read shows, as the reference's "terminal output — Page 1 of 6" (#175): whose
/// output it is, a terminal's or another tool's, and which page of how many, from the note of
/// its result; `None` for a result without the note.
fn page_title(content: &str, terminal_outputs: &HashSet<String>) -> Option<String> {
    let note = content.lines().last()?.strip_prefix("[Page ")?;
    let (page, rest) = note.split_once(" of ")?;
    let (pages, rest) = rest.split_once(" of `")?;
    let handle = rest.split_once('`')?.0;
    let whose = if terminal_outputs.contains(handle) {
        "terminal"
    } else {
        "tool"
    };
    Some(format!("{whose} output — Page {page} of {pages}"))
}

fn retained_handle(content: &str) -> Option<&str> {
    content
        .lines()
        .last()?
        .strip_prefix("[This output is too long for one result, so it was retained as `")?
        .split_once('`')
        .map(|(handle, _)| handle)
}

#[derive(Default)]
struct Run {
    thinking: Vec<String>,
    actions: Vec<Action>,
    message: Option<MessageId>,
    terminal_outputs: HashSet<String>,
}

impl Run {
    fn piece(
        &mut self,
        piece: &Piece,
        message: Option<MessageId>,
        entries: &mut [LocatedEntry],
    ) -> Option<Entry> {
        match piece {
            Piece::User(text) => return Some(Entry::User(text.trim().to_owned())),
            Piece::Prompt { text, message } => {
                return Some(Entry::Prompt {
                    text: text.trim().to_owned(),
                    message: *message,
                });
            }
            Piece::Text(text) => {
                let visible = without_replies(text);
                let visible = visible.trim();
                return (!visible.is_empty()).then(|| Entry::Prose(visible.to_owned()));
            }
            Piece::Comments(comments) => {
                return Some(Entry::Comments {
                    key: String::new(),
                    comments: comments.clone(),
                    avatar: true,
                });
            }
            Piece::Land(report) => return Some(Entry::Land(report.clone())),
            Piece::Delegated { text, .. } | Piece::AgentMessage(text)
                if !text.trim().is_empty() =>
            {
                return Some(Entry::Delegated(text.trim().to_owned()));
            }
            Piece::Subagent(card) => return Some(Entry::Subagent(card.clone())),
            Piece::TerminalUpdate { id, summary } => self.actions.push(Action {
                id: id.clone(),
                kind: ActionKind::TerminalUpdate,
                tool: "terminal".to_owned(),
                title: summary.clone(),
                output: None,
                failed: false,
                duration_ms: None,
            }),
            Piece::SubagentReport { id, summary } => self.actions.push(Action {
                id: id.clone(),
                kind: ActionKind::SubagentReport,
                tool: trama_runtime::SPAWN_SUBTHREAD.to_owned(),
                title: summary.clone(),
                output: None,
                failed: false,
                duration_ms: None,
            }),
            Piece::Thinking(text) => self.thinking.push(text.clone()),
            Piece::Tool { id, name, title } => self.actions.push(Action {
                id: id.clone(),
                kind: ActionKind::of(name),
                tool: name.clone(),
                title: title.clone(),
                output: None,
                failed: false,
                duration_ms: None,
            }),
            Piece::Output {
                id,
                content,
                failed,
                duration_ms,
            } => {
                let ended = Ended {
                    id,
                    content,
                    failed: *failed,
                    duration_ms: *duration_ms,
                };
                attach_output(self, entries, &ended, message);
                return None;
            }
            Piece::Delegated { .. } | Piece::AgentMessage(_) | Piece::MessageBoundary(_) => {
                return None;
            }
        }
        self.message = message;
        None
    }

    fn flush(&mut self, turn: usize, groups: &mut usize, entries: &mut Vec<LocatedEntry>) {
        let thinking = std::mem::take(&mut self.thinking);
        let actions = std::mem::take(&mut self.actions);
        if thinking.is_empty() && actions.is_empty() {
            return;
        }
        let key = format!("{turn}:{groups}");
        *groups += 1;
        let entry = if actions.is_empty() {
            Entry::Thinking {
                key,
                text: thinking.join("\n\n").trim().to_owned(),
            }
        } else {
            Entry::Actions {
                key,
                summary: summary(&actions, !thinking.is_empty()),
                actions,
                thinking,
            }
        };
        entries.push((entry, self.message.take()));
    }
}

/// The one-line summary of a group of actions, as the reference's "Ran a command, read 3 files,
/// thought".
///
/// Each kind comes in the order it first came, with its count, and "thought" ends it when the
/// model thought among them.
pub fn summary(actions: &[Action], thought: bool) -> String {
    let mut kinds: Vec<(ActionKind, usize)> = Vec::new();
    for action in actions {
        match kinds.iter_mut().find(|(kind, _)| *kind == action.kind) {
            Some((_, count)) => *count += 1,
            None => kinds.push((action.kind, 1)),
        }
    }
    let mut parts: Vec<String> = kinds
        .into_iter()
        .map(|(kind, count)| {
            let (verb, one, many) = kind.words();
            if count == 1 {
                format!("{verb} {one}")
            } else {
                format!("{verb} {count} {many}")
            }
        })
        .collect();
    if thought {
        parts.push("thought".to_owned());
    }
    capitalized(&parts.join(", "))
}

fn capitalized(text: &str) -> String {
    let mut characters = text.chars();
    characters.next().map_or_else(String::new, |first| {
        first.to_uppercase().chain(characters).collect()
    })
}

/// The pieces with how long each tool call ran, from the times the turn recorded (#137).
#[must_use]
pub fn with_durations(mut pieces: Vec<Piece>, durations: &BTreeMap<String, u64>) -> Vec<Piece> {
    for piece in &mut pieces {
        if let Piece::Output {
            id, duration_ms, ..
        } = piece
            && let Some(&ran) = durations.get(id.as_str())
        {
            *duration_ms = Some(ran);
        }
    }
    pieces
}

/// How long a command ran, as the reference's terminal card shows it: "18ms" under a second,
/// then "5s", "2m 5s", "1h 3m" and "2d 4h", leaving out a zero second part.
pub fn duration_label(duration_ms: u64) -> String {
    let seconds = duration_ms / 1000;
    let (minutes, hours, days) = (seconds / 60, seconds / 3600, seconds / 86_400);
    let pair = |whole: u64, unit: &str, part: u64, part_unit: &str| {
        if part == 0 {
            format!("{whole}{unit}")
        } else {
            format!("{whole}{unit} {part}{part_unit}")
        }
    };
    if seconds == 0 {
        format!("{duration_ms}ms")
    } else if seconds < 60 {
        format!("{seconds}s")
    } else if seconds < 3600 {
        pair(minutes, "m", seconds % 60, "s")
    } else if seconds < 86_400 {
        pair(hours, "h", minutes % 60, "m")
    } else {
        pair(days, "d", hours % 24, "h")
    }
}

/// The label of thinking alone.
pub const THINKING: &str = "Thinking";
/// The label of the queue's section.
pub const QUEUED: &str = "Queued";

/// The rows of a request's card: what it asks, its buttons and the room around them.
const REQUEST_ROWS: u32 = 3;

/// How many lines of a command's output the transcript shows.
pub const OUTPUT_LINES: usize = 12;

/// A line of the document that the view swaps for a block, or the line a block sits above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// The line's text in the document.
    pub line: Range<usize>,
    pub block: Block,
}

/// A block of the transcript's own, in place of a line of the document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// The person's avatar, beside the first line of a message.
    Avatar,
    /// The folded or open line of thinking or of a group of actions, which toggles on a click.
    Fold {
        key: String,
        label: String,
        open: bool,
        /// Bytes the fold hides from the message's transcript, including line breaks.
        hidden_bytes: usize,
    },
    /// One action of an open group.
    Action(Action),
    /// The queue, with the messages it holds.
    Queue(Vec<String>),
    /// A request that waits for the person, with the buttons that answer it (#138).
    Request(crate::attention::RequestCard),
    /// The result a land thread sent back (#153).
    Land(LandReport),
    /// The icon of the agent that started the subagent, beside the first line of what it sent
    /// (#169).
    AgentAvatar,
    /// The card of a subagent (#169).
    Subagent(SubagentCard),
    /// The comments of a message of the person (#177): "N comments", and when open, each
    /// comment's quote and text.
    Comments {
        key: String,
        comments: Comments,
        open: bool,
    },
}

impl Block {
    /// How many rows the block takes; the avatar takes none, as it draws beside its line.
    pub fn rows(&self) -> u32 {
        match self {
            Self::Avatar | Self::AgentAvatar => 0,
            Self::Action(action) if action.kind == ActionKind::Command => {
                let output = action
                    .output
                    .as_deref()
                    .map_or(0, |output| output.lines().count().min(OUTPUT_LINES));
                u32::try_from(output).unwrap_or(0) + 2
            }
            Self::Fold { .. } | Self::Action(_) | Self::Land(_) | Self::Subagent(_) => 1,
            Self::Queue(messages) => u32::try_from(messages.len()).unwrap_or(0) + 1,
            Self::Comments { comments, open, .. } => {
                let shown = if *open {
                    comments
                        .groups
                        .iter()
                        .map(|group| {
                            2 + group
                                .comments
                                .iter()
                                .map(|entry| crate::thread_view::comment_text_rows(&entry.text))
                                .sum::<usize>()
                        })
                        .sum::<usize>()
                } else {
                    0
                };
                u32::try_from(1 + shown).unwrap_or(u32::MAX)
            }
            Self::Request(card) => {
                let form_rows = card.form.as_ref().map_or(0, |fields| {
                    1 + fields
                        .iter()
                        .map(|field| 3 + field.header().len())
                        .sum::<usize>()
                });
                REQUEST_ROWS.saturating_add(
                    u32::try_from(card.details.len() + form_rows).unwrap_or(u32::MAX),
                )
            }
        }
    }

    /// Whether the block takes the line's place; the avatar sits beside it.
    pub const fn replaces(&self) -> bool {
        !matches!(self, Self::Avatar | Self::AgentAvatar)
    }
}

/// A prompt of the person the transcript shows, which she can edit in place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditablePrompt {
    pub message: MessageId,
    /// Its text in the document.
    pub range: Range<usize>,
}

/// The read-only part of the transcript, as text, with its blocks and its muted text.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Document {
    pub text: String,
    pub blocks: Vec<Placed>,
    /// The prose and user messages, each parsed as its own markdown section.
    pub markdown: Vec<Range<usize>>,
    /// The thinking of open entries, shown muted.
    pub muted: Vec<Range<usize>>,
    /// The prompts the person can edit, in order.
    pub prompts: Vec<EditablePrompt>,
    /// Every message of the person, in order, for the rail of the transcript (#137).
    pub person: Vec<Range<usize>>,
    /// The end of each rendered entry and the persisted message it represents.
    message_ends: Vec<(usize, Option<MessageId>)>,
}

impl Document {
    /// Lays out the entries, each open or folded as `open` says, then the cards of the requests
    /// that wait for the person and the queue at the end. A fold the person has not toggled is
    /// folded, but for a group of actions that ends the transcript, which shows open, as the work
    /// under way.
    pub fn new(
        entries: &[Entry],
        toggled: &HashMap<String, bool>,
        requests: &[crate::attention::RequestCard],
        queue: &[String],
    ) -> Self {
        Self::layout(
            entries.iter().map(|entry| (entry, None)),
            toggled,
            requests,
            queue,
        )
    }

    pub(crate) fn with_messages(
        entries: &[LocatedEntry],
        toggled: &HashMap<String, bool>,
        requests: &[crate::attention::RequestCard],
        queue: &[String],
    ) -> Self {
        Self::layout(
            entries.iter().map(|(entry, message)| (entry, *message)),
            toggled,
            requests,
            queue,
        )
    }

    fn layout<'a>(
        entries: impl ExactSizeIterator<Item = (&'a Entry, Option<MessageId>)>,
        toggled: &HashMap<String, bool>,
        requests: &[crate::attention::RequestCard],
        queue: &[String],
    ) -> Self {
        let mut document = Self::default();
        let last = entries.len().checked_sub(1);
        let mut last_rail_message = None;
        for (index, (entry, message)) in entries.enumerate() {
            let trailing = Some(index) == last && matches!(entry, Entry::Actions { .. });
            let open = entry
                .key()
                .is_some_and(|key| toggled.get(key).copied().unwrap_or(trailing));
            let markers = document.person.len();
            document.entry(entry, open);
            if document.person.len() != markers {
                if message.is_some() && last_rail_message == message {
                    document.person.truncate(markers);
                }
                last_rail_message = message;
            }
            document.message_ends.push((document.text.len(), message));
        }
        for card in requests {
            let detail = card.details.join(" · ");
            let line = one_line(&format!("{}: {} {detail}", card.kind, card.text));
            document.placed_line(&line, Block::Request(card.clone()));
        }
        if !queue.is_empty() {
            let label = queue
                .iter()
                .map(|message| one_line(message))
                .collect::<Vec<_>>()
                .join(" / ");
            document.placed_line(&format!("{QUEUED}: {label}"), Block::Queue(queue.to_vec()));
        }
        document
    }

    pub(crate) fn message_at(&self, offset: usize) -> Option<MessageId> {
        let entry = self.message_ends.partition_point(|(end, _)| *end < offset);
        self.message_ends
            .get(entry)
            .and_then(|(_, message)| *message)
    }

    /// The displayed content of the message under the caret, excluding its leading separator.
    pub(crate) fn message_content_at(&self, caret: usize) -> Option<Range<usize>> {
        let mut range = self.message_range(self.message_at(caret)?)?;
        if range.start > 0 {
            range.start += "\n\n".len();
        }
        (range.start <= caret && caret <= range.end).then_some(range)
    }

    /// Anchors a selection wholly inside one recorded message, in its fully expanded text.
    pub(crate) fn highlight_anchor(&self, selection: Range<usize>) -> Option<(MessageId, usize)> {
        let message = self.message_at(selection.start)?;
        let range = self.message_range(message)?;
        if selection.end > range.end {
            return None;
        }
        let mut offset = selection.start - range.start;
        for (_, at, hidden) in self.folds_in(range) {
            if at >= selection.end {
                break;
            }
            if at > selection.start {
                return None;
            }
            offset += hidden;
        }
        Some((message, offset))
    }

    /// Where the excerpt sits at its saved offset, if that text is visible in the message.
    pub fn locate(&self, message: MessageId, excerpt: &str, offset: usize) -> Option<Range<usize>> {
        let range = self.message_range(message)?;
        if excerpt.is_empty() {
            return None;
        }
        let mut start = range.start.checked_add(offset)?;
        for (_, at, hidden) in self.folds_in(range.clone()) {
            if start < at {
                break;
            }
            start = start.checked_sub(hidden)?;
            if start < at {
                return None;
            }
        }
        let end = start.checked_add(excerpt.len())?;
        (end <= range.end
            && self.text.get(start..end) == Some(excerpt)
            && !self
                .folds_in(range)
                .any(|(_, at, _)| start < at && at < end))
        .then_some(start..end)
    }

    /// Imported comments carry offsets in Delta's text and context around their quote.
    pub(crate) fn locate_comment(&self, group: &CommentGroup) -> Option<Range<usize>> {
        // A comment on a file or a diff has no excerpt in the transcript (#208).
        if group.file.is_some() {
            return None;
        }
        if group.id.is_some() {
            return self.locate(group.message, &group.quote, group.offset);
        }
        let range = self.message_range(group.message)?;
        let text = self.text.get(range.clone())?;
        if group.quote.is_empty() {
            return None;
        }
        let before = group
            .before
            .split_once("\"/>")
            .map_or(group.before.as_str(), |(_, text)| text);
        let after = group
            .after
            .split_once("<omitted-context ")
            .map_or(group.after.as_str(), |(text, _)| text);
        // Imported offsets start in the source text, before layout adds its separator.
        let separator = usize::from(range.start > 0) * "\n\n".len();
        let body = range.start + separator..range.end;
        let saved = if self.markdown.contains(&body) {
            group
                .offset
                .checked_add(separator)
                .and_then(|offset| self.locate(group.message, &group.quote, offset))
        } else {
            None
        };
        let mut matches = text
            .match_indices(&group.quote)
            .map(|(start, quote)| {
                let start = range.start + start;
                start..start + quote.len()
            })
            .filter(|excerpt| {
                saved.as_ref() != Some(excerpt)
                    && !self
                        .folds_in(range.clone())
                        .any(|(_, at, _)| excerpt.start < at && at < excerpt.end)
            })
            .chain(saved.iter().cloned())
            .map(|excerpt| {
                let start = excerpt.start - range.start;
                let end = excerpt.end - range.start;
                let score = u8::from(!before.is_empty() && text[..start].ends_with(before))
                    + u8::from(!after.is_empty() && text[end..].starts_with(after));
                ((score, saved.as_ref() == Some(&excerpt)), excerpt)
            });
        let (mut score, mut best) = matches.next()?;
        let mut tied = false;
        for (other, excerpt) in matches {
            match other.cmp(&score) {
                std::cmp::Ordering::Greater => {
                    (score, best) = (other, excerpt);
                    tied = false;
                }
                std::cmp::Ordering::Equal => tied = true,
                std::cmp::Ordering::Less => {}
            }
        }
        (!tied).then_some(best)
    }

    pub(crate) fn closed_folds(&self, message: MessageId) -> impl Iterator<Item = &str> {
        self.message_range(message)
            .into_iter()
            .flat_map(|range| self.folds_in(range))
            .map(|(key, _, _)| key)
    }

    fn folds_in(&self, range: Range<usize>) -> impl Iterator<Item = (&str, usize, usize)> {
        self.blocks
            .iter()
            .filter_map(move |placed| match &placed.block {
                Block::Fold {
                    key, hidden_bytes, ..
                } if *hidden_bytes > 0
                    && range.start < placed.line.end
                    && placed.line.end <= range.end =>
                {
                    Some((key.as_str(), placed.line.end, *hidden_bytes))
                }
                _ => None,
            })
    }

    /// The text of the entries of the message, from the end of the entry before them.
    pub(crate) fn message_range(&self, message: MessageId) -> Option<Range<usize>> {
        let first = self
            .message_ends
            .iter()
            .position(|(_, shown)| *shown == Some(message))?;
        let last = self
            .message_ends
            .iter()
            .rposition(|(_, shown)| *shown == Some(message))?;
        let start = first
            .checked_sub(1)
            .map_or(0, |before| self.message_ends[before].0);
        Some(start..self.message_ends[last].0)
    }

    /// The subagent whose card is on the line that holds the offset (#169).
    pub fn subagent_at(&self, offset: usize) -> Option<&SubagentCard> {
        self.blocks.iter().find_map(|placed| match &placed.block {
            Block::Subagent(card) if placed.line.start <= offset && offset <= placed.line.end => {
                Some(card)
            }
            _ => None,
        })
    }

    /// The editable prompt whose text holds the offset, its end included.
    pub fn prompt_at(&self, offset: usize) -> Option<&EditablePrompt> {
        self.prompts
            .iter()
            .find(|prompt| prompt.range.start <= offset && offset <= prompt.range.end)
    }

    /// The document with the text of `range`, an editable prompt's, replaced by `text`, as the
    /// person edits the prompt in place: what comes after it moves by the change in length.
    #[must_use]
    pub fn with_prompt_text(&self, range: &Range<usize>, text: &str) -> Self {
        let shift = |offset: usize| {
            if offset >= range.end {
                offset - range.end + range.start + text.len()
            } else {
                offset
            }
        };
        let moved = |moved: &Range<usize>| {
            if moved == range {
                range.start..range.start + text.len()
            } else {
                shift(moved.start)..shift(moved.end)
            }
        };
        let mut replaced = self.text.clone();
        replaced.replace_range(range.clone(), text);
        Self {
            text: replaced,
            blocks: self
                .blocks
                .iter()
                .map(|placed| Placed {
                    line: moved(&placed.line),
                    block: placed.block.clone(),
                })
                .collect(),
            markdown: self.markdown.iter().map(moved).collect(),
            muted: self.muted.iter().map(moved).collect(),
            person: self.person.iter().map(moved).collect(),
            message_ends: self
                .message_ends
                .iter()
                .map(|(end, message)| (shift(*end), *message))
                .collect(),
            prompts: self
                .prompts
                .iter()
                .map(|prompt| EditablePrompt {
                    message: prompt.message,
                    range: moved(&prompt.range),
                })
                .collect(),
        }
    }

    /// The ranges whose markdown the view leaves alone: the lines it swaps for blocks and the muted
    /// thinking.
    pub fn opaque(&self) -> Vec<Range<usize>> {
        self.blocks
            .iter()
            .filter(|placed| placed.block.replaces())
            .map(|placed| placed.line.clone())
            .chain(self.muted.iter().cloned())
            .collect()
    }

    fn entry(&mut self, entry: &Entry, open: bool) {
        match entry {
            Entry::User(text) => {
                self.user_line(text);
            }
            Entry::Prompt { text, message } => {
                let start = self.user_line(text);
                self.prompts.push(EditablePrompt {
                    message: *message,
                    range: start..self.text.len(),
                });
            }
            Entry::Prose(text) => {
                self.markdown_line(text);
            }
            Entry::Land(report) => {
                self.placed_line(&land_line(report), Block::Land(report.clone()));
            }
            Entry::Delegated(_) | Entry::Subagent(_) => self.subagent_entry(entry),
            Entry::Comments {
                key,
                comments,
                avatar,
            } => self.comments(key, comments, *avatar, open),
            Entry::Thinking { key, text } => {
                let hidden_bytes = usize::from(!open && !text.is_empty()) * (1 + text.trim().len());
                self.fold(key, THINKING, open, hidden_bytes);
                if open && !text.is_empty() {
                    self.muted_lines(text);
                }
            }
            Entry::Actions {
                key,
                summary,
                actions,
                thinking,
            } => self.actions(key, summary, actions, thinking, open),
        }
    }

    /// A group of actions: its fold, and when open, its thinking muted and a line per action.
    fn actions(
        &mut self,
        key: &str,
        summary: &str,
        actions: &[Action],
        thinking: &[String],
        open: bool,
    ) {
        let hidden_bytes = if open {
            0
        } else {
            thinking
                .iter()
                .map(|text| text.trim())
                .filter(|text| !text.is_empty())
                .map(|text| 1 + text.len())
                .sum::<usize>()
                + actions
                    .iter()
                    .map(|action| 1 + one_line(&action.title).len())
                    .sum::<usize>()
        };
        self.fold(key, summary, open, hidden_bytes);
        if open {
            for text in thinking.iter().filter(|text| !text.trim().is_empty()) {
                self.muted_lines(text);
            }
            for action in actions {
                self.text.push('\n');
                self.line(&one_line(&action.title), Block::Action(action.clone()));
            }
        }
    }

    /// What a subagent's parent sent it and the cards of the subagents (#169).
    fn subagent_entry(&mut self, entry: &Entry) {
        match entry {
            Entry::Delegated(text) => self.delegated(text),
            Entry::Subagent(card) => self.subagent_card(card),
            _ => {}
        }
    }

    /// What a subagent's parent sent it, with the agent's icon beside its first line (#169).
    fn delegated(&mut self, text: &str) {
        let start = self.markdown_line(text);
        self.blocks.push(Placed {
            line: start..start,
            block: Block::AgentAvatar,
        });
    }

    /// A subagent's card (#169). The cards of the subagents a turn started stack with no blank
    /// line between.
    fn subagent_card(&mut self, card: &SubagentCard) {
        let stacked = matches!(
            self.blocks.last(),
            Some(Placed {
                block: Block::Subagent(_),
                line,
            }) if line.end == self.text.len()
        );
        let block = Block::Subagent(card.clone());
        if stacked {
            self.text.push('\n');
            self.line(&one_line(&card.title), block);
        } else {
            self.placed_line(&one_line(&card.title), block);
        }
    }

    /// The line of a message's comments (#177), with the person's avatar beside it when the
    /// message has no text of its own.
    fn comments(&mut self, key: &str, comments: &Comments, avatar: bool, open: bool) {
        self.placed_line(
            &comments.label(),
            Block::Comments {
                key: key.to_owned(),
                comments: comments.clone(),
                open,
            },
        );
        if avatar {
            let start = self.text.len() - comments.label().len();
            self.person.push(start..self.text.len());
            self.blocks.push(Placed {
                line: start..start,
                block: Block::Avatar,
            });
        }
    }

    /// A message of the person, with her avatar beside its first line.
    fn user_line(&mut self, text: &str) -> usize {
        let start = self.markdown_line(text);
        self.person.push(start..self.text.len());
        self.blocks.push(Placed {
            line: start..start,
            block: Block::Avatar,
        });
        start
    }

    fn markdown_line(&mut self, text: &str) -> usize {
        let start = self.start_entry();
        self.text.push_str(text);
        self.markdown.push(start..self.text.len());
        start
    }

    /// Starts an entry, a blank line after the one before, and gives where it starts.
    fn start_entry(&mut self) -> usize {
        if !self.text.is_empty() {
            self.text.push_str("\n\n");
        }
        self.text.len()
    }

    fn fold(&mut self, key: &str, label: &str, open: bool, hidden_bytes: usize) {
        self.placed_line(
            label,
            Block::Fold {
                key: key.to_owned(),
                label: label.to_owned(),
                open,
                hidden_bytes,
            },
        );
    }

    fn placed_line(&mut self, text: &str, block: Block) {
        self.start_entry();
        self.line(text, block);
    }

    fn line(&mut self, text: &str, block: Block) {
        let start = self.text.len();
        self.text.push_str(text);
        self.blocks.push(Placed {
            line: start..self.text.len(),
            block,
        });
    }

    fn muted_lines(&mut self, text: &str) {
        self.text.push('\n');
        let start = self.text.len();
        self.text.push_str(text.trim());
        self.muted.push(start..self.text.len());
    }
}

/// The reference's event of a land thread's result: "Merged changes into main" or "Merge Failed".
pub fn land_title(report: &LandReport) -> String {
    match (report.outcome, &report.target) {
        (LandOutcome::Landed, Some(target)) => format!("Merged changes into {target}"),
        (LandOutcome::Landed, None) => "Merged".to_owned(),
        (LandOutcome::Failed, _) => "Merge Failed".to_owned(),
    }
}

/// What the result says besides its title: the target of a failure, the commit and CI.
pub fn land_details(report: &LandReport) -> Vec<String> {
    let mut details = Vec::new();
    if report.outcome == LandOutcome::Failed
        && let Some(target) = &report.target
    {
        details.push(target.clone());
    }
    details.extend(report.commit.clone());
    details.extend(
        report
            .ci_status
            .as_ref()
            .map(|status| format!("CI {status}")),
    );
    details.extend(report.reason.clone());
    details
}

/// The line of a land result in the document.
fn land_line(report: &LandReport) -> String {
    let mut line = land_title(report);
    for detail in land_details(report) {
        line.push_str(" · ");
        line.push_str(&detail);
    }
    one_line(&line)
}

/// The text on one line, with every line break turned into a space.
fn one_line(text: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.is_empty() {
        " ".to_owned()
    } else {
        line
    }
}
