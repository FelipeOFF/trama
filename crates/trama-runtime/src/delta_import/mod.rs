//! A importação do histórico do Delta (#179), na parte do #191: a exportação isolada e a prévia
//! (`trama import delta --dry-run`).
//!
//! O isolamento repete o spike (L132, `docs/research/m6-delta-import-spike.md`):
//!
//! 1. recusa rodar com o Delta aberto sobre a pasta de dados ([`processes`]);
//! 2. copia por clone os arquivos da raiz e a pasta da conta numa pasta temporária, sem o `acp/` e
//!    sem as worktrees ([`StagedCopy`]), apagada no fim, inclusive num erro;
//! 3. roda o CLI do Delta sobre a cópia, num sandbox sem escrita na pasta original, salvo
//!    `installation-locks/`, e sem rede externa ([`SandboxedDelta`]);
//! 4. lê `thread list`, `thread data`, `thread show --format full|comments` e `thread tree` de cada
//!    thread ([`export`]) e monta o relatório ([`Report`], L129).
//!
//! O CLI do Delta fica atrás do [`DeltaCli`], que os testes trocam por um falso. Nada aqui grava no
//! banco do Trama: a gravação é o #192.

mod copy;
pub mod formats;
mod processes;
mod report;
mod sandbox;

use std::io;
use std::path::{Path, PathBuf};

pub use copy::{ACCOUNT_FILES, ROOT_FILES, StagedCopy};
pub use processes::{ProcessInfo, open_on, running_processes, serving};
pub use report::{
    Export, ExportedThread, LEFT_OUT, LeftOut, Outcome, Report, ReportEntry, SkipReason,
    ThreadContent, ThreadPreview, Totals, export,
};
pub use sandbox::{INSTALLATION_LOCKS, SANDBOX_EXEC, SandboxedDelta, sandbox_profile};

use crate::Instance;
use crate::settings::{Scope, Settings, SettingsError};

/// A setting do executável do CLI do Delta.
pub const EXECUTABLE_SETTING: &str = "import.delta.executable";
/// A setting da pasta de dados do Delta.
pub const DATA_DIR_SETTING: &str = "import.delta.data_dir";
/// O CLI que vem no bundle do Delta.
pub const DEFAULT_EXECUTABLE: &str = "/Applications/Delta.app/Contents/MacOS/delta";
/// A pasta de dados padrão do Delta.
pub const DEFAULT_DATA_DIR: &str = "~/Library/Application Support/delta";

/// A variável com o arquivo JSON dos processos da máquina, a seam dos testes do binário.
///
/// A prévia lê os processos do arquivo, no lugar da máquina real. O arquivo é uma lista de
/// `{"pid", "exe", "cmd"}`; um arquivo que não vale não tem processo nenhum.
pub const PROCESSES_FILE_VAR: &str = "TRAMA_DELTA_PROCESSES_FILE";

/// Um erro da importação do Delta.
#[derive(Debug, thiserror::Error)]
pub enum DeltaImportError {
    /// O Delta está aberto sobre a pasta de dados.
    #[error(
        "o Delta está aberto sobre {} (processo {pid}): feche o Delta e rode de novo; nada foi copiado",
        root.display()
    )]
    DeltaOpen { root: PathBuf, pid: u32 },
    /// A pasta de dados, ou um arquivo dela, não pôde ser lida.
    #[error("não foi possível ler os dados do Delta em {}: {source}", path.display())]
    DataDir { path: PathBuf, source: io::Error },
    /// O `current-user` não aponta uma conta com banco.
    #[error("{} não aponta uma conta do Delta com o data.sqlite", path.display())]
    Account { path: PathBuf },
    /// A cópia falhou.
    #[error("não foi possível copiar {}: {source}", path.display())]
    Copy { path: PathBuf, source: io::Error },
    /// O CLI do Delta não pôde ser rodado.
    #[error("não foi possível rodar o CLI do Delta {}: {source}", executable.display())]
    Spawn {
        executable: PathBuf,
        source: io::Error,
    },
    /// O `thread list` falhou.
    #[error("o Delta não listou as threads: {message}")]
    List { message: String },
    /// A pasta de dados não tem um caminho em UTF-8, que o perfil do sandbox precisa.
    #[error(
        "o caminho {} não é UTF-8, e o sandbox não consegue protegê-lo",
        path.display()
    )]
    NonUtf8 { path: PathBuf },
    #[error(transparent)]
    Settings(#[from] SettingsError),
}

/// O que uma chamada ao CLI do Delta devolveu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliOutput {
    /// O stdout de uma chamada que deu certo.
    Success(String),
    /// A mensagem de uma chamada que falhou.
    Failure(String),
}

/// O CLI do Delta sobre a cópia: os testes o trocam por um falso.
pub trait DeltaCli {
    /// Roda `delta --database-dir <cópia> <args>`.
    fn run(&self, args: &[&str]) -> Result<CliOutput, DeltaImportError>;
}

/// As settings da importação do Delta, com o `~/` já trocado pela pasta home.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaImportSettings {
    pub executable: PathBuf,
    pub data_dir: PathBuf,
}

impl DeltaImportSettings {
    /// As settings da instância.
    pub fn load(instance: &Instance) -> Result<Self, DeltaImportError> {
        let settings = Settings::load([(Scope::Instance, instance.settings())])?;
        Ok(Self::from_settings(
            &settings,
            std::env::home_dir().as_deref(),
        )?)
    }

    /// As settings de `settings`, com o `~/` trocado por `home`.
    pub fn from_settings(settings: &Settings, home: Option<&Path>) -> Result<Self, SettingsError> {
        let path = |key: &str, default: &str| -> Result<PathBuf, SettingsError> {
            let value = settings
                .get::<String>(key)?
                .unwrap_or_else(|| default.to_owned());
            Ok(expand(&value, home))
        };
        Ok(Self {
            executable: path(EXECUTABLE_SETTING, DEFAULT_EXECUTABLE)?,
            data_dir: path(DATA_DIR_SETTING, DEFAULT_DATA_DIR)?,
        })
    }
}

/// O caminho com o `~/` do começo trocado pela pasta home.
fn expand(path: &str, home: Option<&Path>) -> PathBuf {
    match (path.strip_prefix("~/"), home) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(path),
    }
}

/// A prévia da importação: copia, lê pelo CLI do Delta no sandbox e devolve o relatório, sem
/// gravar nada no Trama. A cópia sai no fim, inclusive num erro.
///
/// Com [`PROCESSES_FILE_VAR`] no ambiente, os processos da máquina saem do arquivo, e não da
/// máquina.
pub fn dry_run(settings: &DeltaImportSettings) -> Result<Report, DeltaImportError> {
    let processes = match std::env::var_os(PROCESSES_FILE_VAR) {
        Some(file) => processes_from_file(Path::new(&file)),
        None => running_processes(),
    };
    dry_run_with(settings, &processes, &std::env::temp_dir())
}

/// Os processos do arquivo de [`PROCESSES_FILE_VAR`].
pub fn processes_from_file(file: &Path) -> Vec<ProcessInfo> {
    #[derive(serde::Deserialize)]
    struct Listed {
        pid: u32,
        #[serde(default)]
        exe: Option<PathBuf>,
        #[serde(default)]
        cmd: Vec<String>,
    }
    let listed: Vec<Listed> = std::fs::read(file)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    listed
        .into_iter()
        .map(|process| ProcessInfo {
            pid: process.pid,
            exe: process.exe,
            cmd: process.cmd.into_iter().map(Into::into).collect(),
        })
        .collect()
}

/// A prévia com os processos da máquina dados e a cópia numa pasta temporária dentro de
/// `temp_parent`.
pub fn dry_run_with(
    settings: &DeltaImportSettings,
    processes: &[ProcessInfo],
    temp_parent: &Path,
) -> Result<Report, DeltaImportError> {
    let root = settings
        .data_dir
        .canonicalize()
        .map_err(|source| DeltaImportError::DataDir {
            path: settings.data_dir.clone(),
            source,
        })?;
    if let Some(pid) = open_on(processes, &root) {
        return Err(DeltaImportError::DeltaOpen { root, pid });
    }
    let staged = StagedCopy::create_in(&root, temp_parent)?;
    let cli = SandboxedDelta::new(
        &settings.executable,
        staged.root(),
        &staged.output_dir(),
        &root,
    )?;
    let export = export(&cli)?;
    Ok(Report::of(&export))
}
