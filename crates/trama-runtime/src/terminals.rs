//! The interactive terminals of the threads (#146, L35): a shell the person opens in the thread's
//! checkout, as the reference's inline terminal, which takes what she types, follows the size of
//! its view and streams what it writes.
//!
//! The pty sits behind the [`PtyHost`] platform trait (L13): [`LocalPty`] runs the shell on this
//! machine, and a client of a runner, such as the mobile app, can bring its own. The runtime keeps
//! a registry of the terminals of each thread, in memory: a terminal lives while this process
//! runs. A terminal can run in the background, out of the transcript, until the person brings it
//! inline again or stops it; one that ends in the background leaves the registry, and one that
//! ends inline stays, ended, for its view.
//!
//! Every change of the registry of a thread goes out on the instance event channel as
//! [`InstanceEvent::TerminalsChanged`], so the sidebar counts the background terminals.
//!
//! The agent's background commands live here too (#175): a `terminal` call with `background`
//! starts one, always in the background, under a `term_…` handle. One that ends stays, ended, so
//! the agent can still read it, and leaves a notice for the agent ([`crate::agent_terminals`]).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::{Duration, Instant};

use tokio::sync::{broadcast, mpsc, oneshot, watch};
use trama_core::{ThreadId, TurnId};
use trama_llm::credentials;

use crate::instance_events::{InstanceEvent, InstanceEvents};
use crate::{Runtime, RuntimeError};

/// The setting of the shell of the interactive terminals; empty or missing, the person's shell
/// (`SHELL`), and `/bin/sh` without one.
pub const SHELL_SETTING: &str = "terminal.shell";

/// The shell when neither the setting nor `SHELL` names one.
const FALLBACK_SHELL: &str = "/bin/sh";

/// The `PATH` of a shell whose environment has none.
const FALLBACK_PATH: &str = "/usr/bin:/bin";

/// How much of what a terminal wrote the runtime keeps, so a view that opens later shows it.
const KEPT_OUTPUT: usize = 512 * 1024;

/// How many chunks of output a slow reader can fall behind before it loses the oldest.
const OUTPUT_CAPACITY: usize = 1024;

/// A descendant can keep the PTY open after its command exits.
const OUTPUT_DRAIN: Duration = Duration::from_secs(1);

/// The id of a terminal, unique in this process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct TerminalId(u64);

impl fmt::Display for TerminalId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

/// The size of a terminal, in cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TerminalSize {
    pub columns: u16,
    pub rows: u16,
}

/// A terminal of a thread, as the registry has it now.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TerminalInfo {
    pub id: TerminalId,
    pub thread: ThreadId,
    /// The shell's name, such as `zsh`.
    pub title: String,
    /// Where the shell started: the thread's checkout or the chosen project's folder.
    pub dir: PathBuf,
    /// Whether it runs out of the transcript.
    pub background: bool,
    /// Whether the shell still runs.
    pub running: bool,
    /// How the shell exited, once it ended on its own; `None` while it runs or when a signal
    /// ended it.
    pub exit_code: Option<i32>,
    pub size: TerminalSize,
    /// The agent's command, for a terminal the agent started (#175); `None` for the person's.
    pub agent: Option<AgentTerminal>,
}

/// A command the agent runs in the background (#175).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentTerminal {
    /// Its `term_…` handle, by which the agent addresses it.
    pub handle: String,
    /// The tool call that started the command.
    pub call_id: String,
    pub command: String,
    pub status: AgentTerminalStatus,
}

/// How an agent's background command is, as the reference tells the agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AgentTerminalStatus {
    Running,
    /// It exited on its own with the code.
    Exited(i32),
    /// Its call's `timeout_ms` passed and it was closed.
    TimedOut,
    /// The agent or the person stopped it.
    Stopped,
    /// It ended without an exit status, as by a signal from elsewhere.
    Ended,
}

/// A thread's additional project folders that can start a terminal.
#[derive(Debug, Clone)]
pub struct TerminalProjects {
    /// The projects attached directly to the thread.
    pub attached: Vec<trama_db::Member>,
    /// The members of the thread's own and attached virtual workspaces.
    pub virtual_members: Vec<trama_db::Member>,
}

/// What a terminal wrote until now and what it writes from now on, with nothing lost between
/// the two.
#[derive(Debug)]
pub struct TerminalOutput {
    pub written: Vec<u8>,
    /// Total bytes written, including bytes older than the replay buffer.
    pub position: usize,
    pub receiver: broadcast::Receiver<Vec<u8>>,
}

/// The command a [`PtyHost`] runs on a new pty.
#[derive(Clone)]
pub struct PtyCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub dir: PathBuf,
    /// The whole environment of the program.
    pub env: Vec<(OsString, OsString)>,
    pub size: TerminalSize,
}

impl fmt::Debug for PtyCommand {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PtyCommand")
            .field("program", &self.program)
            .field("dir", &self.dir)
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

/// What the runtime asks of a running pty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PtyInput {
    /// Bytes for the program, as typed.
    Write(Vec<u8>),
    Resize(TerminalSize),
    /// Ends the program and whatever it started in its process group.
    Kill,
}

/// The ends of a running pty: the output closes when the terminal closes, and `exit` says how the
/// program exited, with `None` when a signal ended it.
#[derive(Debug)]
pub struct PtyChannels {
    pub input: mpsc::UnboundedSender<PtyInput>,
    pub output: mpsc::UnboundedReceiver<Vec<u8>>,
    pub exit: oneshot::Receiver<Option<i32>>,
}

/// The platform behind the interactive terminals (L13). [`PtyHost::spawn`] is called inside a
/// tokio runtime.
pub trait PtyHost: Send + Sync + fmt::Debug + 'static {
    /// Runs the command on a new pty of the size.
    fn spawn(&self, command: PtyCommand) -> io::Result<PtyChannels>;
}

/// The pty of this machine, through the `pty-process` crate the agent's terminal already uses.
#[derive(Debug, Default, Clone, Copy)]
pub struct LocalPty;

impl PtyHost for LocalPty {
    fn spawn(&self, command: PtyCommand) -> io::Result<PtyChannels> {
        local::spawn(command)
    }
}

mod local {
    use std::collections::VecDeque;
    use std::io;
    use std::os::fd::{AsFd as _, OwnedFd};

    use pty_process::{Command, OwnedReadPty, OwnedWritePty, Size};
    use rustix::process::{Pid, Signal};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::process::Child;
    use tokio::sync::{mpsc, oneshot};

    use super::{PtyChannels, PtyCommand, PtyInput, TerminalSize};

    const CHUNK: usize = 8192;

    pub fn spawn(command: PtyCommand) -> io::Result<PtyChannels> {
        let (pty, pts) = pty_process::open().map_err(io::Error::other)?;
        pty.resize(size(command.size)).map_err(io::Error::other)?;
        let control = pty.as_fd().try_clone_to_owned()?;
        let child = Command::new(&command.program)
            .args(&command.args)
            .current_dir(&command.dir)
            .env_clear()
            .envs(command.env)
            .kill_on_drop(true)
            .spawn(pts)
            .map_err(io::Error::other)?;
        let group = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        let (reader, writer) = pty.into_split();
        let (input, inputs) = mpsc::unbounded_channel();
        let (outputs, output) = mpsc::unbounded_channel();
        let (exited, exit) = oneshot::channel();
        tokio::spawn(read(reader, outputs));
        tokio::spawn(drive(child, writer, Group(group), control, inputs, exited));
        Ok(PtyChannels {
            input,
            output,
            exit,
        })
    }

    fn size(size: TerminalSize) -> Size {
        Size::new(size.rows, size.columns)
    }

    /// The process group of the shell, killed when the terminal ends, whatever ends it.
    struct Group(Option<Pid>);

    impl Group {
        fn kill(&mut self) {
            if let Some(group) = self.0.take() {
                // The group may have left already; there is nothing to kill then.
                let _ = rustix::process::kill_process_group(group, Signal::KILL);
            }
        }

        fn stop(&mut self, control: &OwnedFd) {
            // Interactive shells place their foreground job in a separate process group.
            let foreground = rustix::termios::tcgetpgrp(control).ok();
            if let Some(group) = foreground.filter(|group| Some(*group) != self.0) {
                let _ = rustix::process::kill_process_group(group, Signal::HUP);
                let _ = rustix::process::kill_process_group(group, Signal::KILL);
            }
            if let Some(group) = self.0 {
                let _ = rustix::process::kill_process_group(group, Signal::HUP);
            }
            self.kill();
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            self.kill();
        }
    }

    async fn read(mut reader: OwnedReadPty, outputs: mpsc::UnboundedSender<Vec<u8>>) {
        let mut buffer = vec![0; CHUNK];
        // The end of the file, or `EIO`, once nobody holds the terminal.
        while let Ok(read @ 1..) = reader.read(&mut buffer).await {
            if outputs.send(buffer[..read].to_vec()).is_err() {
                break;
            }
        }
    }

    async fn drive(
        mut child: Child,
        mut writer: OwnedWritePty,
        mut group: Group,
        control: OwnedFd,
        mut inputs: mpsc::UnboundedReceiver<PtyInput>,
        exited: oneshot::Sender<Option<i32>>,
    ) {
        let mut open = true;
        let mut pending = VecDeque::new();
        let status = loop {
            tokio::select! {
                input = inputs.recv(), if open => match input {
                    Some(PtyInput::Write(bytes)) => pending.extend(bytes),
                    Some(PtyInput::Resize(new)) => {
                        let _ = writer.resize(size(new));
                    }
                    Some(PtyInput::Kill) | None => {
                        open = false;
                        group.stop(&control);
                    }
                },
                result = writer.write(pending.as_slices().0), if open && !pending.is_empty() => {
                    // A blocked write must never keep Stop or child exit from being handled.
                    match result {
                        Ok(written @ 1..) => { pending.drain(..written); }
                        _ => pending.clear(),
                    }
                }
                status = child.wait() => break status,
            }
        };
        // What the shell left in its group goes with it.
        group.kill();
        let _ = exited.send(status.ok().and_then(|status| status.code()));
    }
}

/// One terminal of the registry.
struct Entry {
    info: TerminalInfo,
    input: mpsc::UnboundedSender<PtyInput>,
    output: broadcast::Sender<Vec<u8>>,
    written: VecDeque<u8>,
    position: usize,
    started: Instant,
    /// Why an agent's command is being ended, once someone ends it.
    ending: Option<AgentTerminalStatus>,
    /// Whether its end wakes no turn: the thread or the app is going away (#175).
    quiet: bool,
    closed: watch::Receiver<()>,
}

impl Entry {
    fn matches_agent(&self, thread: ThreadId, handle: &str) -> bool {
        self.info.thread == thread
            && self
                .info
                .agent
                .as_ref()
                .is_some_and(|agent| agent.handle == handle)
    }

    /// Asks the program to end; an agent's running command ends as `why`.
    fn kill(&mut self, why: AgentTerminalStatus) {
        if self.input.send(PtyInput::Kill).is_ok()
            && self.info.running
            && self.info.agent.is_some()
            && self.ending.is_none()
        {
            self.ending = Some(why);
        }
    }
}

/// An agent's background command that ended and that the agent was not told of yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EndedCommand {
    pub handle: String,
    pub command: String,
    pub status: AgentTerminalStatus,
    /// What it wrote, as the registry kept it.
    pub output: Vec<u8>,
}

/// An agent's background command, as the registry has it now.
#[derive(Debug, Clone)]
pub struct AgentCommand {
    pub agent: AgentTerminal,
    pub running_for: Duration,
    pub output: Vec<u8>,
}

/// The terminals of this process, by id.
pub struct Terminals {
    host: Arc<dyn PtyHost>,
    events: InstanceEvents,
    state: Mutex<State>,
    agent_start: Mutex<()>,
}

#[derive(Default)]
struct State {
    next: u64,
    entries: BTreeMap<TerminalId, Entry>,
    /// The agent's commands that ended, by thread, until a round tells the agent.
    ended: HashMap<ThreadId, Vec<EndedCommand>>,
    /// The first turn of each local executor's chain. A busy thread delivers its own notices.
    turns: HashMap<ThreadId, TurnId>,
    wakes: Option<mpsc::UnboundedSender<ThreadId>>,
    agent_shutting_down: bool,
}

impl State {
    fn wake_idle(&self, thread: ThreadId) {
        if !self.agent_shutting_down
            && !self.turns.contains_key(&thread)
            && self
                .ended
                .get(&thread)
                .is_some_and(|notices| !notices.is_empty())
            && let Some(wakes) = &self.wakes
        {
            let _ = wakes.send(thread);
        }
    }
}

impl fmt::Debug for Terminals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Terminals")
            .field("host", &self.host)
            .finish_non_exhaustive()
    }
}

impl Terminals {
    pub fn new(host: Arc<dyn PtyHost>, events: InstanceEvents) -> Arc<Self> {
        Arc::new(Self {
            host,
            events,
            state: Mutex::default(),
            agent_start: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self, thread: ThreadId) {
        self.events.send(InstanceEvent::TerminalsChanged { thread });
    }

    /// Starts an agent's terminal login (L194) on a pty of its own, under a thread id that only
    /// names its terminal, with the whole environment of the login and the terminal's `TERM`.
    pub(crate) fn open_sign_in(
        self: &Arc<Self>,
        login: trama_acp::LoginCommand,
        dir: PathBuf,
        size: TerminalSize,
    ) -> io::Result<(TerminalInfo, watch::Receiver<()>)> {
        let trama_acp::LoginCommand {
            program,
            args,
            env: variables,
            ..
        } = login;
        let mut variables: Vec<(OsString, OsString)> = variables
            .into_iter()
            .filter(|(name, _)| name != "TERM" && name != "COLORTERM")
            .collect();
        variables.push(("TERM".into(), "xterm-256color".into()));
        variables.push(("COLORTERM".into(), "truecolor".into()));
        let command = PtyCommand {
            program,
            args,
            dir,
            env: variables,
            size,
        };
        let terminal = self.open(ThreadId::new(), command, None)?;
        let closed = self
            .state()
            .entries
            .get(&terminal.id)
            .map(|entry| entry.closed.clone())
            .ok_or_else(|| io::Error::other("the login terminal was closed"))?;
        Ok((terminal, closed))
    }

    /// Starts the command for the thread and follows it; an agent's command starts in the
    /// background.
    fn open(
        self: &Arc<Self>,
        thread: ThreadId,
        command: PtyCommand,
        agent: Option<AgentTerminal>,
    ) -> io::Result<TerminalInfo> {
        let title = command
            .program
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let (dir, size) = (command.dir.clone(), command.size);
        let channels = self.host.spawn(command)?;
        let (close, closed) = watch::channel(());
        let info = {
            let mut state = self.state();
            state.next += 1;
            let info = TerminalInfo {
                id: TerminalId(state.next),
                thread,
                title,
                dir,
                background: agent.is_some(),
                running: true,
                exit_code: None,
                size,
                agent,
            };
            state.entries.insert(
                info.id,
                Entry {
                    info: info.clone(),
                    input: channels.input,
                    output: broadcast::channel(OUTPUT_CAPACITY).0,
                    written: VecDeque::new(),
                    position: 0,
                    started: Instant::now(),
                    ending: None,
                    quiet: false,
                    closed,
                },
            );
            info
        };
        let terminals = Arc::downgrade(self);
        let id = info.id;
        tokio::spawn(async move {
            Self::pump(terminals, id, channels.output, channels.exit).await;
            drop(close);
        });
        self.changed(thread);
        Ok(info)
    }

    /// Passes what the terminal writes to its readers, and marks it ended when the shell exits.
    async fn pump(
        terminals: Weak<Self>,
        id: TerminalId,
        mut output: mpsc::UnboundedReceiver<Vec<u8>>,
        mut exit: oneshot::Receiver<Option<i32>>,
    ) {
        let code = tokio::select! {
            () = Self::read_output(&terminals, id, &mut output) => exit.await,
            code = &mut exit => {
                let _ = tokio::time::timeout(OUTPUT_DRAIN, Self::read_output(&terminals, id, &mut output)).await;
                code
            }
        };
        if let Some(terminals) = terminals.upgrade() {
            terminals.ended(id, code.ok().flatten());
        }
    }

    async fn read_output(
        terminals: &Weak<Self>,
        id: TerminalId,
        output: &mut mpsc::UnboundedReceiver<Vec<u8>>,
    ) {
        while let Some(chunk) = output.recv().await {
            let Some(terminals) = terminals.upgrade() else {
                return;
            };
            terminals.written(id, chunk);
        }
    }

    fn written(&self, id: TerminalId, chunk: Vec<u8>) {
        if let Some(entry) = self.state().entries.get_mut(&id) {
            entry.position += chunk.len();
            entry.written.extend(&chunk);
            let excess = entry.written.len().saturating_sub(KEPT_OUTPUT);
            entry.written.drain(..excess);
            let _ = entry.output.send(chunk);
        }
    }

    /// Tells `wakes` of each agent's command that ends, from now on.
    pub(crate) fn wake_with(&self, wakes: mpsc::UnboundedSender<ThreadId>) {
        self.state().wakes = Some(wakes);
    }

    pub(crate) fn turn_started(&self, thread: ThreadId, turn: TurnId) {
        self.state().turns.insert(thread, turn);
    }

    /// Hands any notices left after the last round to the idle listener, unless cancelled.
    pub(crate) fn turn_finished(&self, thread: ThreadId, turn: TurnId, wake: bool) {
        let mut state = self.state();
        if state.turns.get(&thread) == Some(&turn) {
            state.turns.remove(&thread);
            if wake {
                state.wake_idle(thread);
            }
        }
    }

    fn ended(&self, id: TerminalId, code: Option<i32>) {
        let thread = {
            let mut state = self.state();
            let Some(entry) = state.entries.get_mut(&id) else {
                return;
            };
            entry.info.running = false;
            entry.info.exit_code = code;
            let thread = entry.info.thread;
            let ending = entry.ending;
            if let Some(agent) = &mut entry.info.agent {
                agent.status = match (ending, code) {
                    (Some(why), _) => why,
                    (None, Some(code)) => AgentTerminalStatus::Exited(code),
                    (None, None) => AgentTerminalStatus::Ended,
                };
                let ended = EndedCommand {
                    handle: agent.handle.clone(),
                    command: agent.command.clone(),
                    status: agent.status,
                    output: entry.written.iter().copied().collect(),
                };
                if !entry.quiet {
                    state.ended.entry(thread).or_default().push(ended);
                    state.wake_idle(thread);
                }
            } else if entry.info.background {
                state.entries.remove(&id);
            }
            thread
        };
        self.changed(thread);
    }

    /// Starts the agent's command in the background under the handle; past `timeout`, it is
    /// closed.
    pub(crate) fn start_agent(
        self: &Arc<Self>,
        thread: ThreadId,
        agent: AgentTerminal,
        command: PtyCommand,
        timeout: Option<Duration>,
    ) -> Result<(), String> {
        let _start = self
            .agent_start
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if self.state().agent_shutting_down {
            return Err(
                "The app is closing and cannot start another background terminal.".to_owned(),
            );
        }
        let running: Vec<_> = self
            .agent_commands(thread)
            .into_iter()
            .filter(|agent| agent.status == AgentTerminalStatus::Running)
            .collect();
        if running.len() >= crate::agent_terminals::MAX_RUNNING {
            return Err(crate::agent_terminals::limit_error(&running));
        }
        let info = self
            .open(thread, command, Some(agent))
            .map_err(|error| format!("The command could not start: {error}"))?;
        if let Some(timeout) = timeout {
            let terminals = Arc::downgrade(self);
            let id = info.id;
            tokio::spawn(async move {
                tokio::time::sleep(timeout).await;
                if let Some(terminals) = terminals.upgrade()
                    && let Some(entry) = terminals.state().entries.get_mut(&id)
                {
                    entry.kill(AgentTerminalStatus::TimedOut);
                }
            });
        }
        Ok(())
    }

    /// The agent's commands of the thread, the oldest first.
    pub(crate) fn agent_commands(&self, thread: ThreadId) -> Vec<AgentTerminal> {
        self.state()
            .entries
            .values()
            .filter(|entry| entry.info.thread == thread)
            .filter_map(|entry| entry.info.agent.clone())
            .collect()
    }

    pub(crate) fn agent_command(&self, thread: ThreadId, handle: &str) -> Option<AgentCommand> {
        self.state()
            .entries
            .values()
            .find(|entry| entry.matches_agent(thread, handle))
            .and_then(|entry| {
                Some(AgentCommand {
                    agent: entry.info.agent.clone()?,
                    running_for: entry.started.elapsed(),
                    output: entry.written.iter().copied().collect(),
                })
            })
    }

    /// Returns the state observed when asking the command to stop.
    pub(crate) fn stop_agent(&self, thread: ThreadId, handle: &str) -> Option<AgentTerminalStatus> {
        self.state()
            .entries
            .values_mut()
            .find(|entry| entry.matches_agent(thread, handle))
            .and_then(|entry| {
                let status = entry.info.agent.as_ref()?.status;
                if status == AgentTerminalStatus::Running {
                    entry.kill(AgentTerminalStatus::Stopped);
                }
                Some(status)
            })
    }

    /// Claims the notices, so only one delivery path can write them.
    pub(crate) fn take_ended(&self, thread: ThreadId) -> Vec<EndedCommand> {
        self.state().ended.remove(&thread).unwrap_or_default()
    }

    pub(crate) fn take_idle_ended(&self, thread: ThreadId) -> Vec<EndedCommand> {
        let mut state = self.state();
        if state.agent_shutting_down || state.turns.contains_key(&thread) {
            return Vec::new();
        }
        state.ended.remove(&thread).unwrap_or_default()
    }

    /// Puts back, before any that came meanwhile, the notices a turn could not open with.
    pub(crate) fn restore_ended(&self, thread: ThreadId, mut taken: Vec<EndedCommand>) {
        let mut state = self.state();
        let pending = state.ended.entry(thread).or_default();
        taken.append(pending);
        *pending = taken;
        drop(state);
    }

    /// Stops and waits for the agent commands before removing a checkout or leaving the app.
    /// A shutdown also prevents new agent commands from starting.
    pub(crate) async fn stop_agent_commands(&self, thread: Option<ThreadId>) {
        let closed = {
            let _start = self
                .agent_start
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            let mut state = self.state();
            if thread.is_none() {
                state.agent_shutting_down = true;
            }
            state
                .entries
                .values_mut()
                .filter_map(|entry| {
                    if entry.info.running
                        && entry.info.agent.is_some()
                        && thread.is_none_or(|thread| entry.info.thread == thread)
                    {
                        entry.quiet = true;
                        entry.kill(AgentTerminalStatus::Stopped);
                        Some(entry.closed.clone())
                    } else {
                        None
                    }
                })
                .collect::<Vec<_>>()
        };
        for mut terminal in closed {
            let _ = terminal.changed().await;
        }
    }

    /// Ends every terminal of the thread and forgets them, as when the thread goes away.
    pub fn forget_thread(&self, thread: ThreadId) {
        let removed = {
            let mut state = self.state();
            let before = state.entries.len();
            state.entries.retain(|_, entry| {
                let keep = entry.info.thread != thread;
                if !keep {
                    let _ = entry.input.send(PtyInput::Kill);
                }
                keep
            });
            state.ended.remove(&thread);
            before != state.entries.len()
        };
        if removed {
            self.changed(thread);
        }
    }
}

impl Runtime {
    /// Stops the app's agent commands before shutting down its executor.
    pub async fn stop_background_commands_on_shutdown(&self) {
        self.inner.terminals.stop_agent_commands(None).await;
    }

    /// Reads the thread's attachments and virtual workspace members from the same snapshot.
    /// The scope resolves members in isolated checkouts.
    pub async fn terminal_projects(
        &self,
        thread: ThreadId,
    ) -> Result<TerminalProjects, RuntimeError> {
        self.inner
            .db
            .run(move |db| {
                let scope = db.thread_scope(thread)?;
                Ok(TerminalProjects {
                    attached: scope.attachments,
                    virtual_members: scope
                        .members
                        .into_iter()
                        .chain(scope.attached_members)
                        .collect(),
                })
            })
            .await
    }

    /// Opens an interactive shell for the thread (#146), in the thread's checkout, on a pty of
    /// the size: the shell of [`SHELL_SETTING`] or the person's, with the environment of the
    /// process less the providers' credentials. The terminal starts inline.
    pub async fn open_terminal(
        &self,
        thread: ThreadId,
        size: TerminalSize,
    ) -> Result<TerminalInfo, RuntimeError> {
        self.open_terminal_in(thread, None, size).await
    }

    /// Opens an interactive shell for the thread as [`Runtime::open_terminal`], in the folder of
    /// one of its projects (#174), as the reference's "New Terminal" offers each project of the
    /// thread: its checkout, a member of its virtual workspace or a project attached to it. A
    /// folder that is none of them is refused with [`RuntimeError::TerminalNotStarted`]; `None`
    /// is the thread's checkout.
    pub async fn open_terminal_in(
        &self,
        thread: ThreadId,
        project: Option<&Path>,
        size: TerminalSize,
    ) -> Result<TerminalInfo, RuntimeError> {
        let _checkout = crate::isolation::lock_checkout(&self.inner, thread)?;
        let (folders, start, workspace_root) = self
            .inner
            .db
            .run(move |db| {
                let found = db.thread(thread)?;
                if found.archived {
                    return Err(trama_db::DbError::ThreadArchived {
                        thread: thread.to_string(),
                    });
                }
                let scope = crate::virtual_workspace::thread_scope(db, thread)?;
                let folders: Vec<PathBuf> = std::iter::once(scope.root.clone())
                    .chain(scope.roots())
                    .chain(
                        scope
                            .attachments
                            .iter()
                            .chain(&scope.attached_members)
                            .map(|member| member.root.clone()),
                    )
                    .collect();
                Ok((
                    folders,
                    scope.start(),
                    db.workspace_root(found.workspace_id)?,
                ))
            })
            .await?;
        let dir = match project {
            None => start,
            Some(project) => project_folder(folders, project).ok_or_else(|| {
                RuntimeError::TerminalNotStarted {
                    thread,
                    reason: format!("{} is not a project of the thread", project.display()),
                }
            })?,
        };
        let settings = self
            .inner
            .settings(workspace_root.as_deref().or(Some(dir.as_path())))?;
        let vars = self.inner.env_vars.list();
        let program = shell(settings.get::<String>(SHELL_SETTING)?, &vars);
        let command = PtyCommand {
            program,
            args: Vec::new(),
            dir,
            env: environment(vars, self.inner.home.as_deref()),
            size,
        };
        self.inner
            .terminals
            .open(thread, command, None)
            .map_err(|error| RuntimeError::TerminalNotStarted {
                thread,
                reason: error.to_string(),
            })
    }

    /// The terminals of the thread, the oldest first.
    pub fn terminals(&self, thread: ThreadId) -> Vec<TerminalInfo> {
        self.inner
            .terminals
            .state()
            .entries
            .values()
            .filter(|entry| entry.info.thread == thread)
            .map(|entry| entry.info.clone())
            .collect()
    }

    /// How many terminals of the thread run in the background ("1 background terminal running").
    pub fn background_terminals(&self, thread: ThreadId) -> usize {
        self.inner
            .terminals
            .state()
            .entries
            .values()
            .filter(|entry| {
                entry.info.thread == thread && entry.info.background && entry.info.running
            })
            .count()
    }

    /// One snapshot of background terminal counts for the sidebar's thread rows.
    pub fn background_terminal_counts(&self) -> HashMap<ThreadId, usize> {
        let mut counts = HashMap::new();
        for entry in self.inner.terminals.state().entries.values() {
            if entry.info.background && entry.info.running {
                *counts.entry(entry.info.thread).or_default() += 1;
            }
        }
        counts
    }

    /// What the terminal wrote until now, and its output from now on; `None` for a terminal the
    /// registry no longer has.
    pub fn terminal_output(&self, terminal: TerminalId) -> Option<TerminalOutput> {
        self.inner
            .terminals
            .state()
            .entries
            .get(&terminal)
            .map(|entry| TerminalOutput {
                written: entry.written.iter().copied().collect(),
                position: entry.position,
                receiver: entry.output.subscribe(),
            })
    }

    /// Writes the bytes to the terminal's program, as typed. Returns whether the terminal still
    /// runs to take them.
    pub fn write_terminal(&self, terminal: TerminalId, bytes: &[u8]) -> bool {
        let state = self.inner.terminals.state();
        state.entries.get(&terminal).is_some_and(|entry| {
            entry.info.running && entry.input.send(PtyInput::Write(bytes.to_vec())).is_ok()
        })
    }

    /// Gives the terminal a new size, which its program sees.
    pub fn resize_terminal(&self, terminal: TerminalId, size: TerminalSize) {
        let mut state = self.inner.terminals.state();
        if let Some(entry) = state.entries.get_mut(&terminal)
            && entry.info.size != size
        {
            entry.info.size = size;
            let _ = entry.input.send(PtyInput::Resize(size));
        }
    }

    /// Sends the terminal to the background, out of the transcript, or brings it inline again
    /// ("Bring Inline").
    pub fn set_terminal_background(&self, terminal: TerminalId, background: bool) {
        let thread = {
            let mut state = self.inner.terminals.state();
            match state.entries.get_mut(&terminal) {
                Some(entry) if entry.info.running && entry.info.background != background => {
                    entry.info.background = background;
                    entry.info.thread
                }
                _ => return,
            }
        };
        self.inner.terminals.changed(thread);
    }

    /// Ends the terminal's program and what it started ("Stop Process").
    pub fn stop_terminal(&self, terminal: TerminalId) {
        let mut state = self.inner.terminals.state();
        if let Some(entry) = state.entries.get_mut(&terminal) {
            entry.kill(AgentTerminalStatus::Stopped);
        }
    }

    /// Ends the programs of every terminal of the thread ("Stop All Terminals"), the agent's
    /// commands among them.
    pub fn stop_terminals(&self, thread: ThreadId) {
        let mut state = self.inner.terminals.state();
        for entry in state.entries.values_mut() {
            if entry.info.thread == thread {
                entry.kill(AgentTerminalStatus::Stopped);
            }
        }
    }
}

/// The shell to run: the setting's, the person's or the fallback.
fn shell(setting: Option<String>, vars: &[(String, String)]) -> PathBuf {
    setting
        .filter(|shell| !shell.trim().is_empty())
        .or_else(|| {
            vars.iter()
                .find(|(name, value)| name == "SHELL" && !value.is_empty())
                .map(|(_, value)| value.clone())
        })
        .unwrap_or_else(|| FALLBACK_SHELL.to_owned())
        .into()
}

/// The shell's environment: the process's, without the providers' credentials, so no key shows in
/// a terminal the agent may read later, with a terminal type the emulator understands.
fn environment(vars: Vec<(String, String)>, home: Option<&Path>) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = vars
        .into_iter()
        .filter(|(name, _)| {
            !credentials::credential_env_vars().any(|var| var == name)
                && !matches!(name.as_str(), "TERM" | "COLORTERM")
        })
        .map(|(name, value)| (name.into(), value.into()))
        .collect();
    let has = |env: &[(OsString, OsString)], name: &str| env.iter().any(|(var, _)| var == name);
    if !has(&env, "PATH") {
        env.push(("PATH".into(), FALLBACK_PATH.into()));
    }
    if let Some(home) = home
        && !has(&env, "HOME")
    {
        env.push(("HOME".into(), home.as_os_str().to_owned()));
    }
    env.push(("TERM".into(), "xterm-256color".into()));
    env.push(("COLORTERM".into(), "truecolor".into()));
    env
}

/// The registered folder for a terminal choice, including choices made through links or `..`.
fn project_folder(folders: Vec<PathBuf>, project: &Path) -> Option<PathBuf> {
    if let Some(folder) = folders.iter().find(|folder| folder.as_path() == project) {
        return Some(folder.clone());
    }
    let project = project.canonicalize().ok()?;
    folders
        .into_iter()
        .find(|folder| folder.canonicalize().is_ok_and(|folder| folder == project))
}
