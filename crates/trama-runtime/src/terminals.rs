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
//! [`InstanceEvent::TerminalsChanged`], so the sidebar counts the background terminals. The
//! agent's `terminal` tool is apart and does not use this registry.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::OsString;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use tokio::sync::{broadcast, mpsc, oneshot};
use trama_core::ThreadId;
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
}

/// The terminals of this process, by id.
pub struct Terminals {
    host: Arc<dyn PtyHost>,
    events: InstanceEvents,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next: u64,
    entries: BTreeMap<TerminalId, Entry>,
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
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn changed(&self, thread: ThreadId) {
        self.events.send(InstanceEvent::TerminalsChanged { thread });
    }

    /// Starts the command for the thread and follows it.
    fn open(self: &Arc<Self>, thread: ThreadId, command: PtyCommand) -> io::Result<TerminalInfo> {
        let title = command
            .program
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let (dir, size) = (command.dir.clone(), command.size);
        let channels = self.host.spawn(command)?;
        let info = {
            let mut state = self.state();
            state.next += 1;
            let info = TerminalInfo {
                id: TerminalId(state.next),
                thread,
                title,
                dir,
                background: false,
                running: true,
                exit_code: None,
                size,
            };
            state.entries.insert(
                info.id,
                Entry {
                    info: info.clone(),
                    input: channels.input,
                    output: broadcast::channel(OUTPUT_CAPACITY).0,
                    written: VecDeque::new(),
                    position: 0,
                },
            );
            info
        };
        tokio::spawn(Self::pump(
            Arc::downgrade(self),
            info.id,
            channels.output,
            channels.exit,
        ));
        self.changed(thread);
        Ok(info)
    }

    /// Passes what the terminal writes to its readers, and marks it ended when the shell exits.
    async fn pump(
        terminals: Weak<Self>,
        id: TerminalId,
        mut output: mpsc::UnboundedReceiver<Vec<u8>>,
        exit: oneshot::Receiver<Option<i32>>,
    ) {
        tokio::pin!(exit);
        let mut ended = false;
        loop {
            tokio::select! {
                chunk = output.recv() => match chunk {
                    Some(chunk) => {
                        let Some(terminals) = terminals.upgrade() else { return };
                        terminals.written(id, chunk);
                    }
                    None => break,
                },
                code = &mut exit, if !ended => {
                    ended = true;
                    let Some(terminals) = terminals.upgrade() else { return };
                    terminals.ended(id, code.ok().flatten());
                }
            }
        }
        if !ended {
            let code = exit.await.ok().flatten();
            if let Some(terminals) = terminals.upgrade() {
                terminals.ended(id, code);
            }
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

    fn ended(&self, id: TerminalId, code: Option<i32>) {
        let thread = {
            let mut state = self.state();
            let Some(entry) = state.entries.get_mut(&id) else {
                return;
            };
            entry.info.running = false;
            entry.info.exit_code = code;
            let thread = entry.info.thread;
            if entry.info.background {
                state.entries.remove(&id);
            }
            thread
        };
        self.changed(thread);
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
            before != state.entries.len()
        };
        if removed {
            self.changed(thread);
        }
    }
}

impl Runtime {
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
        self.inner.terminals.open(thread, command).map_err(|error| {
            RuntimeError::TerminalNotStarted {
                thread,
                reason: error.to_string(),
            }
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
        let state = self.inner.terminals.state();
        if let Some(entry) = state.entries.get(&terminal) {
            let _ = entry.input.send(PtyInput::Kill);
        }
    }

    /// Ends the programs of every terminal of the thread ("Stop All Terminals").
    pub fn stop_terminals(&self, thread: ThreadId) {
        let state = self.inner.terminals.state();
        for entry in state.entries.values() {
            if entry.info.thread == thread {
                let _ = entry.input.send(PtyInput::Kill);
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
