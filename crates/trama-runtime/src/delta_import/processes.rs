//! Os processos do Delta na máquina: o app aberto, que impede a importação (L132), e o
//! `delta-app` headless que o CLI sobe sobre a cópia, parado antes de a cópia sair.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// O nome do executável do app do Delta, com janela ou headless.
const APP_NAME: &str = "delta-app";
/// O bundle do Delta.
const BUNDLE: &str = "Delta.app";
/// O CLI do Delta, que só fala com o app e não abre o banco.
const CLI_NAME: &str = "delta";
/// A flag que escolhe o diretório de dados.
const DATABASE_DIR_FLAG: &str = "--database-dir";
/// A flag do app sem janela, que o CLI sobe para atender um pedido.
const HEADLESS_FLAG: &str = "--no-window";

/// Um processo da máquina: o pid, o executável e os argumentos.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessInfo {
    pub pid: u32,
    pub exe: Option<PathBuf>,
    pub cmd: Vec<OsString>,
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
    system.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    system
        .processes()
        .iter()
        .map(|(pid, process)| ProcessInfo {
            pid: pid.as_u32(),
            exe: process.exe().map(Path::to_path_buf),
            cmd: process.cmd().to_vec(),
        })
        .collect()
}

/// O primeiro processo do Delta que pode estar usando a pasta de dados `root`.
///
/// O app com janela conta sempre, salvo quando um `--database-dir` o põe em outra pasta: ele pode
/// trocar de banco sem reabrir. O headless conta só quando o `--database-dir` dele é `root` ou fica
/// dentro dela; os outros servem a outras cópias.
pub fn open_on(processes: &[ProcessInfo], root: &Path) -> Option<u32> {
    processes.iter().find_map(|process| {
        let app = delta_app(process)?;
        let uses_root = match &app.database_dir {
            Some(dir) => same_or_inside(dir, root),
            None => !app.headless,
        };
        uses_root.then_some(process.pid)
    })
}

/// Os apps do Delta cujo `--database-dir` fica dentro de `copy`: os que o CLI subiu sobre a cópia.
pub fn serving(processes: &[ProcessInfo], copy: &Path) -> Vec<u32> {
    processes
        .iter()
        .filter(|process| {
            delta_app(process)
                .and_then(|app| app.database_dir)
                .is_some_and(|dir| same_or_inside(&dir, copy))
        })
        .map(|process| process.pid)
        .collect()
}

/// Mata os apps do Delta que servem a cópia e espera cada um sair.
pub fn stop_serving(copy: &Path) {
    let pids = serving(&running_processes(), copy);
    if pids.is_empty() {
        return;
    }
    let mut system = System::new();
    let pids: Vec<sysinfo::Pid> = pids.into_iter().map(sysinfo::Pid::from_u32).collect();
    system.refresh_processes(ProcessesToUpdate::Some(&pids), true);
    for pid in pids {
        if let Some(process) = system.process(pid) {
            // O app só tem a cópia, que vai ser apagada; o SIGKILL não perde nada.
            let _ = process.kill_and_wait();
        }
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
    let is_app = name == OsStr::new(APP_NAME) || (in_bundle && name != OsStr::new(CLI_NAME));
    is_app.then(|| DeltaApp {
        database_dir: database_dir(&process.cmd),
        headless: process.cmd.iter().any(|arg| arg == HEADLESS_FLAG),
    })
}

/// O valor do `--database-dir`, separado ou em `--database-dir=<dir>`.
fn database_dir(cmd: &[OsString]) -> Option<PathBuf> {
    let mut args = cmd.iter();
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
fn same_or_inside(path: &Path, root: &Path) -> bool {
    let resolve = |path: &Path| path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
    resolve(path).starts_with(resolve(root))
}
