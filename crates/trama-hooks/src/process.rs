//! O processo de um hook `command` (I09 do grill do M4b).
//!
//! A forma shell roda com `bash -c`, ou `pwsh -Command` com `shell: "powershell"`, e a forma exec
//! roda o executável no PATH, sem shell. O cwd é
//! a raiz do checkout, a entrada JSON vai no stdin, e o stdout e o stderr voltam em pipes
//! separados, sem terminal.
//!
//! O hook roda num grupo de processos próprio. O cancelamento, o fim do prazo e o descarte da
//! execução matam o grupo inteiro, com o que o hook deixou no fundo. Depois que o hook sai, a
//! leitura espera um pouco pelo resto da saída: um processo que ficou no fundo segurando o pipe
//! não prende o evento.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::process::{ExitStatus, Stdio};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio_util::sync::CancellationToken;

use crate::hook::{Command, Shell};

/// Quanto a leitura espera o resto da saída depois que o hook sai.
const DRAIN: Duration = Duration::from_secs(2);

/// Como um processo de hook terminou.
#[derive(Debug)]
pub enum Ended {
    /// O processo saiu, com o código e o que escreveu.
    Exited {
        status: ExitStatus,
        stdout: String,
        stderr: String,
    },
    /// O processo não pôde começar.
    NotStarted(String),
    /// O prazo venceu, e o grupo foi morto.
    TimedOut(Duration),
    /// O evento foi cancelado, e o grupo foi morto.
    Interrupted,
}

/// O que um processo de hook enxerga.
#[derive(Debug, Clone, Copy)]
pub struct Launch<'a> {
    /// O ambiente inteiro do processo.
    pub environment: &'a [(OsString, OsString)],
    /// O cwd do processo: a raiz do checkout.
    pub dir: &'a Path,
    /// Onde o grupo do hook fica anotado enquanto roda, para morrer com o motor.
    pub groups: Option<&'a Groups>,
}

/// Os grupos de processos dos hooks em segundo plano que ainda rodam.
#[derive(Debug, Default)]
pub struct Groups(Mutex<HashSet<i32>>);

impl Groups {
    fn insert(&self, leader: i32) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(leader);
    }

    fn remove(&self, leader: i32) {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&leader);
    }

    /// Mata cada grupo que ainda roda.
    pub fn kill_all(&self) {
        let mut leaders = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        for leader in leaders.drain().filter_map(Pid::from_raw) {
            // O grupo pode já ter saído inteiro; não há o que matar.
            let _ = rustix::process::kill_process_group(leader, Signal::KILL);
        }
    }
}

/// Roda o hook com `input` no stdin até ele sair, o prazo vencer ou o evento ser cancelado. Sem
/// prazo, o hook roda até sair ou ser cancelado.
pub async fn run(
    command: &Command,
    launch: Launch<'_>,
    input: Vec<u8>,
    limit: Option<Duration>,
    cancel: &CancellationToken,
) -> Ended {
    let mut child = match spawn(command, launch) {
        Ok(child) => child,
        Err(error) => return Ended::NotStarted(error.to_string()),
    };
    let mut group = Group::of(&child);
    let registered = launch.groups.zip(group.leader.map(Pid::as_raw_nonzero));
    if let Some((groups, leader)) = registered {
        groups.insert(leader.get());
    }
    if let Some(mut stdin) = child.stdin.take() {
        // Um hook que não lê o stdin fecha o pipe; a escrita que falha não muda nada.
        tokio::spawn(async move {
            let _ = stdin.write_all(&input).await;
        });
    }
    let deadline = async {
        match limit {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    };
    let ended = tokio::select! {
        ended = collect(&mut child) => ended,
        () = deadline => Ended::TimedOut(limit.unwrap_or_default()),
        () = cancel.cancelled() => Ended::Interrupted,
    };
    if let Some((groups, leader)) = registered {
        groups.remove(leader.get());
    }
    if matches!(ended, Ended::Exited { .. }) {
        // O que o hook deixou no fundo continua; depois que o líder sai, o número do grupo pode
        // passar a outro processo.
        group.leader = None;
    }
    ended
}

fn spawn(command: &Command, launch: Launch<'_>) -> std::io::Result<Child> {
    let mut process = if let Some(args) = &command.args {
        let mut process =
            tokio::process::Command::new(placeholders(&command.command, launch.environment));
        process.args(args.iter().map(|arg| placeholders(arg, launch.environment)));
        process
    } else {
        let (shell, flag) = match command.shell {
            Shell::Bash => ("bash", "-c"),
            Shell::PowerShell => ("pwsh", "-Command"),
        };
        let mut process = tokio::process::Command::new(shell);
        process.arg(flag).arg(&command.command);
        process
    };
    process
        .current_dir(launch.dir)
        .env_clear()
        .envs(launch.environment.iter().cloned())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0)
        .kill_on_drop(true)
        .spawn()
}

/// O texto com cada `${NOME}` de uma variável do ambiente do hook trocado pelo valor dela, como o
/// Claude Code faz na forma exec, onde nenhum shell expande as variáveis.
fn placeholders(text: &str, environment: &[(OsString, OsString)]) -> String {
    environment
        .iter()
        .fold(text.to_owned(), |text, (name, value)| {
            let (Some(name), Some(value)) = (name.to_str(), value.to_str()) else {
                return text;
            };
            text.replace(&format!("${{{name}}}"), value)
        })
}

/// Lê o stdout e o stderr até o processo sair e os pipes fecharem, ou até o fim da espera pelo
/// resto da saída.
async fn collect(child: &mut Child) -> Ended {
    let mut stdout = Pipe::new(child.stdout.take());
    let mut stderr = Pipe::new(child.stderr.take());
    let status = loop {
        tokio::select! {
            () = stdout.read(), if stdout.open() => {}
            () = stderr.read(), if stderr.open() => {}
            status = child.wait() => break status,
        }
    };
    let _ = tokio::time::timeout(DRAIN, async {
        while stdout.open() || stderr.open() {
            tokio::select! {
                () = stdout.read(), if stdout.open() => {}
                () = stderr.read(), if stderr.open() => {}
            }
        }
    })
    .await;
    match status {
        Ok(status) => Ended::Exited {
            status,
            stdout: stdout.text(),
            stderr: stderr.text(),
        },
        Err(error) => Ended::NotStarted(error.to_string()),
    }
}

/// Um pipe de saída do processo e o que já veio dele.
struct Pipe<R> {
    reader: Option<R>,
    read: Vec<u8>,
}

impl<R: AsyncRead + Unpin> Pipe<R> {
    const fn new(reader: Option<R>) -> Self {
        Self {
            reader,
            read: Vec::new(),
        }
    }

    const fn open(&self) -> bool {
        self.reader.is_some()
    }

    /// Lê o próximo pedaço; o fim do pipe, ou um erro, o fecha.
    async fn read(&mut self) {
        let Some(reader) = &mut self.reader else {
            return;
        };
        match reader.read_buf(&mut self.read).await {
            Ok(1..) => {}
            Ok(0) | Err(_) => self.reader = None,
        }
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.read).into_owned()
    }
}

/// O grupo de processos do hook, morto quando a execução para antes de ele sair, inclusive quando
/// ela é descartada no meio.
struct Group {
    /// O líder do grupo enquanto ele roda.
    leader: Option<Pid>,
}

impl Group {
    fn of(child: &Child) -> Self {
        let leader = child
            .id()
            .and_then(|id| i32::try_from(id).ok())
            .and_then(Pid::from_raw);
        Self { leader }
    }
}

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(leader) = self.leader {
            // O grupo pode já ter saído inteiro; não há o que matar.
            let _ = rustix::process::kill_process_group(leader, Signal::KILL);
        }
    }
}
