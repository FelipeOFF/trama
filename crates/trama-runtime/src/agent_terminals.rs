//! The agent's background commands (#175, H12 revised), as the reference's: a `terminal` call with
//! `background` starts the command under a `term_…` handle and returns at once, the command
//! outlives the turn, and the agent reads its status and output, stops it or lists the thread's.
//!
//! When one ends, by itself, by its `timeout_ms` or stopped, the agent gets a
//! `<terminal-notification>` in a `user` message before the next request: the next round of the
//! open turn, or the first of the next turn. A thread runs at most [`MAX_RUNNING`] of them at once.
//! The commands live in the registry of the thread's terminals ([`crate::terminals`]), so the
//! sidebar and the composer bar count them, and archiving or deleting the thread stops them.

use std::fmt::Write as _;
use std::hash::{BuildHasher as _, Hasher as _};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use trama_core::{ContentBlock, Role, ThreadId};
use trama_tools::terminal::{HANDLE_PREFIX, Prepared, visible};

use crate::round::TurnContext;
use crate::terminals::{
    AgentCommand, AgentTerminal, AgentTerminalStatus, EndedCommand, PtyCommand, TerminalSize,
    Terminals,
};
use crate::{RuntimeError, TurnEvent};

/// How many background commands a thread runs at once, as the reference's.
pub const MAX_RUNNING: usize = 10;

/// The tag of the notice that tells the agent a background command ended.
const TAG: &str = "terminal-notification";

/// How many of the last lines of its output the notice carries.
const LAST_LINES: usize = 20;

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
}

impl BackgroundTerminals {
    pub(crate) const fn new(terminals: Arc<Terminals>, thread: ThreadId) -> Self {
        Self { terminals, thread }
    }

    /// Starts the command in the background and says how to follow it; refused past
    /// [`MAX_RUNNING`].
    pub(crate) fn start(
        &self,
        command: String,
        prepared: Prepared,
        timeout: Option<Duration>,
    ) -> Result<String, String> {
        let running: Vec<AgentTerminal> = self
            .terminals
            .agent_commands(self.thread)
            .into_iter()
            .map(|command| command.agent)
            .filter(|agent| agent.status == AgentTerminalStatus::Running)
            .collect();
        if running.len() >= MAX_RUNNING {
            let mut list = String::new();
            for agent in &running {
                let _ = write!(list, "\n- {}: {}", agent.handle, agent.command);
            }
            return Err(format!(
                "This thread already runs {MAX_RUNNING} background terminals. Stop one with \
                 {{\"session_id\": \"<id>\", \"stop\": true}} before starting another. Running \
                 terminals:{list}"
            ));
        }
        let handle = new_handle();
        let agent = AgentTerminal {
            handle: handle.clone(),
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
            .start_agent(self.thread, agent, pty, timeout)
            .map_err(|error| format!("The command could not start: {error}"))?;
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
        let command = self.find(handle)?;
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
        let command = self.find(handle)?;
        if self.terminals.stop_agent(self.thread, handle) {
            Ok(format!(
                "Asked terminal `{handle}` to stop. You'll receive a <terminal-notification> once \
                 it has."
            ))
        } else {
            Ok(format!(
                "Terminal `{handle}` was not running; it {}.",
                settled(command.agent.status)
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
            .map(|command| {
                let agent = &command.agent;
                let state = match agent.status {
                    AgentTerminalStatus::Running => "running".to_owned(),
                    status => settled(status),
                };
                format!("- `{}` ({state}): {}", agent.handle, agent.command)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn find(&self, handle: &str) -> Result<AgentCommand, String> {
        self.terminals
            .agent_commands(self.thread)
            .into_iter()
            .find(|command| command.agent.handle == handle)
            .ok_or_else(|| {
                format!(
                    "no background terminal `{handle}` exists in this thread; list them with \
                     {{\"list\": true}}"
                )
            })
    }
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
        AgentTerminalStatus::Ended | AgentTerminalStatus::Running => "ended",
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
    let lines: Vec<&str> = output.trim_end_matches('\n').lines().collect();
    let last = lines[lines.len().saturating_sub(LAST_LINES)..].join("\n");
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

/// Records, before the round's request, the notices of the thread's background commands that
/// ended since the last round, in a `user` message the model reads.
pub async fn deliver(context: &TurnContext) -> Result<(), RuntimeError> {
    let ended = context.inner.terminals.take_ended(context.turn.thread_id);
    if ended.is_empty() {
        return Ok(());
    }
    let content: Vec<ContentBlock> = ended
        .iter()
        .map(|ended| ContentBlock::Text {
            text: notification(ended),
        })
        .collect();
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let message = context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, Role::User, content.clone(), version)
        })
        .await?;
    context.notify(TurnEvent::TerminalUpdates { message });
    Ok(())
}
