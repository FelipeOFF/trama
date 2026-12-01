//! Os processos do Delta na máquina: o app aberto, que impede a importação (L132), e o
//! `delta-app` headless que o CLI sobe sobre a cópia, parado antes de a cópia sair.

use std::ffi::{OsStr, OsString};
use std::fs;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sysinfo::{Process, ProcessRefreshKind, ProcessStatus, ProcessesToUpdate, System, UpdateKind};

use super::DeltaImportError;

/// O nome do executável do app do Delta, com janela ou headless.
const APP_NAME: &str = "delta-app";
/// O bundle do Delta.
const BUNDLE: &str = "Delta.app";
/// A flag que escolhe o diretório de dados.
const DATABASE_DIR_FLAG: &str = "--database-dir";
/// A flag do app sem janela, que o CLI sobe para atender um pedido.
const HEADLESS_FLAG: &str = "--no-window";

pub(super) const STOP_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) const POLL_INTERVAL: Duration = Duration::from_millis(20);

/// Um processo da máquina: o pid, o executável e os argumentos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub exe: Option<PathBuf>,
    pub cmd: Vec<OsString>,
    pub cwd: Option<PathBuf>,
}

/// Um app do Delta em execução.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DeltaApp {
    /// O `--database-dir`, quando o processo recebeu um.
    database_dir: Option<PathBuf>,
    headless: bool,
}

/// Os processos da máquina, com o executável e os argumentos.
pub fn running_processes() -> Vec<ProcessInfo> {
    let mut system = System::new();
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
    system
        .processes()
        .values()
        .filter(|process| process.status() != ProcessStatus::Zombie)
        .map(process_info)
        .collect()
}

fn refresh_kind() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing()
        .with_cmd(UpdateKind::Always)
        .with_exe(UpdateKind::Always)
        .with_cwd(UpdateKind::Always)
}

fn process_info(process: &Process) -> ProcessInfo {
    ProcessInfo {
        pid: process.pid().as_u32(),
        exe: process.exe().map(Path::to_path_buf),
        cmd: process.cmd().to_vec(),
        cwd: process.cwd().map(Path::to_path_buf),
    }
}

/// O primeiro processo do Delta que pode estar usando a pasta de dados `root`.
///
/// Sem um diretório identificável, o app pode estar usando a pasta padrão.
pub fn open_on(processes: &[ProcessInfo], root: &Path) -> Option<u32> {
    processes.iter().find_map(|process| {
        let app = delta_app(process)?;
        let uses_root = match &app.database_dir {
            Some(dir) if dir.is_absolute() => same_or_inside(dir, root),
            _ => true,
        };
        uses_root.then_some(process.pid)
    })
}

/// Os apps do Delta cujo `--database-dir` fica dentro de `copy`: os que o CLI subiu sobre a cópia.
pub fn serving(processes: &[ProcessInfo], copy: &Path) -> Vec<u32> {
    processes
        .iter()
        .filter(|process| serves_copy(process, copy))
        .map(|process| process.pid)
        .collect()
}

fn serves_copy(process: &ProcessInfo, copy: &Path) -> bool {
    delta_app(process).is_some_and(|app| {
        app.headless
            && app
                .database_dir
                .is_some_and(|dir| dir.is_absolute() && same_or_inside(&dir, copy))
    })
}

/// Mata os apps do Delta que servem a cópia e espera cada um sair.
pub(super) fn stop_serving(copy: &Path) -> Result<(), DeltaImportError> {
    let started = Instant::now();
    let mut system = System::new();
    loop {
        system.refresh_processes_specifics(ProcessesToUpdate::All, true, refresh_kind());
        let mut pending = system
            .processes()
            .values()
            .filter(|process| {
                process.status() != ProcessStatus::Zombie
                    && serves_copy(&process_info(process), copy)
            })
            .peekable();
        let Some(first) = pending.peek() else {
            return Ok(());
        };
        if started.elapsed() >= STOP_TIMEOUT {
            return Err(DeltaImportError::Headless {
                pid: first.pid().as_u32(),
            });
        }
        for process in pending {
            let _ = process.kill();
        }
        std::thread::sleep(POLL_INTERVAL);
    }
}

/// O app do Delta deste processo; `None` quando o processo é outra coisa, como o próprio CLI.
fn delta_app(process: &ProcessInfo) -> Option<DeltaApp> {
    let program = process
        .exe
        .as_deref()
        .or_else(|| process.cmd.first().map(Path::new))?;
    let name = program.file_name()?;
    let in_bundle = program
        .components()
        .any(|part| part.as_os_str() == OsStr::new(BUNDLE));
    let is_app = name == OsStr::new(APP_NAME) || (in_bundle && name == OsStr::new("Delta"));
    is_app.then(|| DeltaApp {
        database_dir: database_dir(&process.cmd).map(|dir| match &process.cwd {
            Some(cwd) if dir.is_relative() => cwd.join(dir),
            _ => dir,
        }),
        headless: process.cmd.iter().any(|arg| arg == HEADLESS_FLAG),
    })
}

/// O valor do `--database-dir`, separado ou em `--database-dir=<dir>`.
fn database_dir(cmd: &[OsString]) -> Option<PathBuf> {
    let mut args = cmd.iter().skip(1).take_while(|arg| *arg != "--");
    while let Some(arg) = args.next() {
        if arg == DATABASE_DIR_FLAG {
            return args.next().map(PathBuf::from);
        }
        let inline = arg
            .to_str()
            .and_then(|arg| arg.strip_prefix(DATABASE_DIR_FLAG))
            .and_then(|rest| rest.strip_prefix('='));
        if let Some(dir) = inline {
            return Some(PathBuf::from(dir));
        }
    }
    None
}

/// Se `path` é `root` ou fica dentro dela, comparando os caminhos resolvidos quando existem.
pub(super) fn same_or_inside(path: &Path, root: &Path) -> bool {
    let resolve = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    let path = resolve(path);
    let root = resolve(root);
    path.starts_with(&root)
        || fs::metadata(root).is_ok_and(|root| {
            path.ancestors().any(|dir| {
                fs::metadata(dir).is_ok_and(|m| m.dev() == root.dev() && m.ino() == root.ino())
            })
        })
}
