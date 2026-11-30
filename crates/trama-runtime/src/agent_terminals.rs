//! The agent's background commands (#175, H12 revised), as the reference's: a `terminal` call with
//! `background` starts the command under a `term_…` handle and returns at once, the command
//! outlives the turn, and the agent reads its status and output, stops it or lists the thread's.
//!
//! When one ends, by itself, by its `timeout_ms` or stopped, the agent gets a
//! `<terminal-notification>` in a `user` message before the next request of the open turn. With
//! the thread idle, the runtime opens a turn by itself with the notices, as the reference wakes the
//! thread (L86); a turn that ends with notices still to deliver does the same, unless the person
//! cancelled it. A command that ends because its thread or the app goes away wakes nothing. A
//! thread runs at most [`MAX_RUNNING`] of them at once.
//! The commands live in the registry of the thread's terminals ([`crate::terminals`]), so the
//! sidebar and the composer bar count them, and archiving or deleting the thread stops them.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use trama_core::{ContentBlock, Role, ThreadId, TurnId};
use trama_tools::terminal::{HANDLE_PREFIX, Prepared, visible};

use crate::round::TurnContext;
use crate::runtime::Runtime;
use crate::terminals::{
    AgentTerminal, AgentTerminalStatus, EndedCommand, PtyCommand, TerminalSize, Terminals,
};
use crate::{RuntimeError, TurnEvent, TurnHandle};

/// How many background commands a thread runs at once, as the reference's.
pub const MAX_RUNNING: usize = 10;

/// The tag of the notice that tells the agent a background command ended.
const TAG: &str = "terminal-notification";

/// How many of the last lines of its output the notice carries.
const LAST_LINES: usize = 200;
const LAST_BYTES: usize = 16 * 1024;

/// The size of the terminal of a background command.
const SIZE: TerminalSize = TerminalSize {
    columns: 120,
    rows: 40,
};

/// The background terminals of the thread of a call.
#[derive(Debug, Clone)]
pub struct BackgroundTerminals {
    terminals: Arc<Terminals>,
    thread: ThreadId,
    call_id: String,
}

impl BackgroundTerminals {
    pub(crate) const fn new(terminals: Arc<Terminals>, thread: ThreadId) -> Self {
        Self {
            terminals,
            thread,
            call_id: String::new(),
        }
    }

    pub(crate) fn bind_call(&mut self, id: &str) {
        id.clone_into(&mut self.call_id);
    }

    /// Starts the command in the background and says how to follow it; refused past
    /// [`MAX_RUNNING`].
    pub(crate) fn start(
        &self,
        command: String,
        prepared: Prepared,
        timeout: Option<Duration>,
    ) -> Result<String, String> {
        let handle = new_handle();
        let agent = AgentTerminal {
            handle: handle.clone(),
            call_id: self.call_id.clone(),
            command,
            status: AgentTerminalStatus::Running,
        };
        let pty = PtyCommand {
            program: PathBuf::from(prepared.program),
            args: prepared.args,
            dir: prepared.dir,
            env: prepared.env,
            size: SIZE,
        };
        self.terminals
            .start_agent(self.thread, agent, pty, timeout)?;
        let mut started = format!(
            "Started in the background as terminal `{handle}`. You'll receive a \
             <terminal-notification> when it exits.\nRead its status and output with \
             {{\"session_id\": \"{handle}\"}}, or stop it with {{\"session_id\": \"{handle}\", \
             \"stop\": true}}."
        );
        if let Some(timeout) = timeout {
            let _ = write!(
                started,
                " It is closed once it has run for {} ms in total.",
                timeout.as_millis()
            );
        }
        Ok(started)
    }

    /// The command's status and what it wrote so far.
    pub(crate) fn status(&self, handle: &str) -> Result<String, String> {
        let command = self
            .terminals
            .agent_command(self.thread, handle)
            .ok_or_else(|| unknown_handle(handle))?;
        let agent = &command.agent;
        let state = match agent.status {
            AgentTerminalStatus::Running => {
                format!("has been running for {}", seconds(command.running_for))
            }
            status => settled(status),
        };
        let output = visible(&command.output);
        Ok(format!(
            "Terminal `{handle}` {state}. Command: {}\nOutput so far:\n{output}",
            agent.command
        ))
    }

    /// Stops the command, or says how it already ended.
    pub(crate) fn stop(&self, handle: &str) -> Result<String, String> {
        let status = self
            .terminals
            .stop_agent(self.thread, handle)
            .ok_or_else(|| unknown_handle(handle))?;
        if status == AgentTerminalStatus::Running {
            Ok(format!(
                "Asked terminal `{handle}` to stop. You'll receive a <terminal-notification> once \
                 it has."
            ))
        } else {
            Ok(format!(
                "Terminal `{handle}` was not running; it {}.",
                settled(status)
            ))
        }
    }

    /// The thread's background commands, with their handles and statuses.
    pub(crate) fn list(&self) -> String {
        let commands = self.terminals.agent_commands(self.thread);
        if commands.is_empty() {
            return "This thread has no background terminals.".to_owned();
        }
        commands
            .iter()
            .map(|agent| {
                let state = match agent.status {
                    AgentTerminalStatus::Running => "running".to_owned(),
                    status => settled(status),
                };
                format!("- `{}` ({state}): {}", agent.handle, agent.command)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

fn unknown_handle(handle: &str) -> String {
    format!(
        "no background terminal `{handle}` exists in this thread; list them with {{\"list\": true}}"
    )
}

/// Lists the commands that are holding all available slots in the thread.
pub fn limit_error(running: &[AgentTerminal]) -> String {
    let mut list = String::new();
    for agent in running {
        let _ = write!(list, "\n- {}: {}", agent.handle, agent.command);
    }
    format!(
        "This thread already runs {MAX_RUNNING} background terminals. Stop one with \
         {{\"session_id\": \"<id>\", \"stop\": true}} before starting another. Running \
         terminals:{list}"
    )
}

/// A new handle: `term_` and 12 lowercase hex digits, unique in this process.
fn new_handle() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u64(NEXT.fetch_add(1, Ordering::Relaxed));
    format!("{HANDLE_PREFIX}{:012x}", hasher.finish() & 0xffff_ffff_ffff)
}

fn seconds(duration: Duration) -> String {
    format!("{}s", duration.as_secs())
}

/// How an ended command ended, as the reference words it.
fn settled(status: AgentTerminalStatus) -> String {
    match status {
        AgentTerminalStatus::Exited(code) => format!("exited with code {code}"),
        AgentTerminalStatus::TimedOut => "timed out and was closed".to_owned(),
        AgentTerminalStatus::Stopped => "was stopped".to_owned(),
        AgentTerminalStatus::Ended | AgentTerminalStatus::Running => {
            "ended without an exit status".to_owned()
        }
    }
}

/// The name of the status in the notice.
const fn status_name(status: AgentTerminalStatus) -> &'static str {
    match status {
        AgentTerminalStatus::Exited(_) => "exited",
        AgentTerminalStatus::TimedOut => "timed_out",
        AgentTerminalStatus::Stopped => "stopped",
        AgentTerminalStatus::Ended | AgentTerminalStatus::Running => "unavailable",
    }
}

/// The notice that tells the agent the command ended, with its last output.
fn notification(ended: &EndedCommand) -> String {
    let handle = &ended.handle;
    let code = match ended.status {
        AgentTerminalStatus::Exited(code) => format!(" exit_code=\"{code}\""),
        _ => String::new(),
    };
    let output = visible(&ended.output);
    let output = output.trim_end();
    let start = output.ceil_char_boundary(output.len().saturating_sub(LAST_BYTES));
    let tail = &output[start..];
    let last = tail
        .rmatch_indices('\n')
        .nth(LAST_LINES - 1)
        .map_or(tail, |(index, _)| &tail[index + 1..]);
    let mut text = format!(
        "<{TAG} terminal_id=\"{handle}\" status=\"{}\"{code}>\nBackground terminal `{handle}` \
         {}. Command: {}\nRead its full output with {{\"session_id\": \"{handle}\"}}.\n",
        status_name(ended.status),
        settled(ended.status),
        ended.command
    );
    if !last.is_empty() {
        let _ = write!(text, "\nLast output:\n{last}\n");
    }
    let _ = write!(text, "</{TAG}>");
    text
}

/// What the transcript shows of a `<terminal-notification>`, as the reference's "Background
/// terminal exited with code 0: npm test", with the first line of the command; `None` for any
/// other text.
pub fn terminal_update(text: &str) -> Option<String> {
    let text = text.trim();
    let rest = text.strip_prefix(&format!("<{TAG} "))?;
    if !text.ends_with(&format!("</{TAG}>")) {
        return None;
    }
    let (attributes, body) = rest.split_once(">\n")?;
    let attribute = |name: &str| {
        let start = attributes.find(&format!("{name}=\""))? + name.len() + 2;
        let end = attributes[start..].find('"')? + start;
        Some(&attributes[start..end])
    };
    let command = body.lines().next()?.split_once(". Command: ")?.1.to_owned();
    let summary = match attribute("status")? {
        "exited" => format!(
            "Background terminal exited with code {}",
            attribute("exit_code")?
        ),
        "timed_out" => "Background terminal timed out".to_owned(),
        "stopped" => "Background terminal stopped".to_owned(),
        _ => "Background terminal ended".to_owned(),
    };
    Some(format!("{summary}: {command}"))
}

/// The turns the runtime opened by itself for the notices (#175), by thread, until a view takes
/// one to follow it.
#[derive(Debug, Default)]
pub struct WokenTurns(Mutex<HashMap<ThreadId, TurnHandle>>);

impl WokenTurns {
    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, TurnHandle>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn start(&self, thread: ThreadId, spawn: impl FnOnce() -> TurnHandle) {
        // The store can react to TurnStarted before spawn returns.
        self.lock().insert(thread, spawn());
    }

    pub(crate) fn finish(&self, thread: ThreadId, turn: TurnId) {
        let mut handles = self.lock();
        if handles
            .get(&thread)
            .is_some_and(|handle| handle.turn() == turn)
        {
            handles.remove(&thread);
        }
    }
}

/// Listens to the agent's commands that end, and opens a turn in each idle thread with its
/// notices. The listener ends with the runtime's last clone.
pub fn listen(runtime: &Runtime) {
    let (wakes, mut woken) = tokio::sync::mpsc::unbounded_channel();
    runtime.inner.terminals.wake_with(wakes);
    let weak = runtime.downgrade();
    tokio::spawn(async move {
        while let Some(thread) = woken.recv().await {
            let Some(runtime) = weak.upgrade() else {
                break;
            };
            wake(&runtime, thread).await;
        }
    });
}

/// Opens a turn in the thread with the notices it has not delivered, when it has no open turn:
/// an open turn delivers them in its next round, and wakes the thread again when it ends.
async fn wake(runtime: &Runtime, thread: ThreadId) {
    let inner = &runtime.inner;
    let open = inner
        .db
        .run(move |db| Ok(db.open_turn(thread)?.is_some()))
        .await;
    if !matches!(open, Ok(false)) {
        return;
    }
    let ended = inner.terminals.take_idle_ended(thread);
    if ended.is_empty() {
        return;
    }
    let content = ended
        .iter()
        .map(|ended| ContentBlock::Text {
            text: notification(ended),
        })
        .collect();
    if let Err(error) = runtime.wake_thread(thread, content).await {
        tracing::info!(%thread, %error, "the background terminal notices opened no turn");
        inner.terminals.restore_ended(thread, ended);
    }
}

impl Runtime {
    /// The turn this runtime opened by itself in the thread for the agent's background commands
    /// that ended (#175), for a view to follow while it runs; `None` when there is none, or it
    /// already ended and the transcript holds it.
    pub fn take_woken_turn(&self, thread: ThreadId) -> Option<TurnHandle> {
        self.inner
            .woken
            .lock()
            .remove(&thread)
            .filter(|handle| !handle.is_finished())
    }
}

/// Records, before the round's request, the notices of the thread's background commands that
/// ended since the last round, in a `user` message the model reads.
pub async fn deliver(context: &TurnContext) -> Result<(), RuntimeError> {
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let terminals = &context.inner.terminals;
    let ended = terminals.take_ended(thread);
    if ended.is_empty() {
        return Ok(());
    }
    let content: Vec<ContentBlock> = ended
        .iter()
        .map(|ended| ContentBlock::Text {
            text: notification(ended),
        })
        .collect();
    let result = context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, Role::User, content.clone(), version)
        })
        .await;
    let message = result.inspect_err(|_| terminals.restore_ended(thread, ended))?;
    context.notify(TurnEvent::TerminalUpdates { message });
    Ok(())
}
