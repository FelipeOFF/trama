//! A importação do histórico do Delta (#179): a exportação isolada e a prévia
//! (`trama import delta --dry-run`, #191) e a gravação das threads do motor do Delta (#192) e dos
//! agentes ACP (#194).
//!
//! O isolamento repete o spike (L132, `docs/research/m6-delta-import-spike.md`):
//!
//! 1. recusa rodar com o Delta aberto sobre a pasta de dados ([`processes`]);
//! 2. copia por clone os arquivos da raiz e a pasta da conta numa pasta temporária, sem o `acp/` e
//!    sem as worktrees ([`StagedCopy`]), apagada no fim, inclusive num erro;
//! 3. roda o CLI do Delta sobre a cópia, num sandbox sem escrita na pasta original, salvo
//!    `installation-locks/`, e sem rede externa ([`SandboxedDelta`]);
//! 4. lê `thread list`, `thread data`, `thread show --format full` e `thread tree` de cada
//!    thread ([`export`]) e monta o relatório ([`Report`], L129).
//!
//! O CLI do Delta fica atrás do [`DeltaCli`], que os testes trocam por um falso. A gravação no
//! Trama (#192) converte cada thread ([`convert`]) e a grava pelo runtime ([`import()`]), com o
//! relatório dela ([`ImportReport`]). Uma thread de agente ACP (#194) continua no agente do Trama
//! equivalente, numa sessão nova, ou entra somente leitura ([`agents`]). As filhas se ligam às
//! mães como subagentes nativos ou forks (#195, [`links`]).

pub mod agents;
mod anchors;
mod comments;
pub mod convert;
mod copy;
pub mod formats;
mod import;
pub mod links;
mod processes;
mod report;
mod sandbox;

use std::io;
use std::path::{Path, PathBuf};

pub use agents::{AcpAgent, AgentMap, NOTICE_KEY, TramaAgent};
pub use comments::CommentsLeft;
pub use convert::ImagesLeft;
pub use copy::{ACCOUNT_FILES, DATABASE, ROOT_FILES, StagedCopy};
pub use import::{
    Context, ImportEntry, ImportReport, ImportStatus, ImportTotals, LeftOutOfThread, Linked,
    Planned, SOURCE, Skipped, TAG, TAG_COLOR, Target, Unlinked, import, plan,
};
pub use links::{Family, Parent, Relatives};
pub use processes::{ProcessInfo, open_on, running_processes, serving};
pub use report::{
    Export, ExportedThread, LEFT_OUT, LeftOut, Outcome, Report, ReportEntry, SkipReason,
    ThreadContent, ThreadPreview, Totals, export,
};
pub use sandbox::{INSTALLATION_LOCKS, SANDBOX_EXEC, SANDBOX_PROFILE, SandboxedDelta};

use crate::settings::{Scope, Settings, SettingsError};
use crate::{CancellationToken, Instance};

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
/// Com a variável, a lista do arquivo substitui a inspeção da máquina: os testes do binário não
/// dependem dos processos do Mac em que rodam, como um Delta aberto (#237). Cada entrada pode
/// conter `{"pid", "exe", "cmd", "cwd"}`.
#[cfg(feature = "test-support")]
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
    #[error("o Delta abriu {} durante a cópia (processo {pid}); feche o Delta e rode de novo", root.display())]
    DeltaOpenedDuringCopy { root: PathBuf, pid: u32 },
    #[error("os dados do Delta mudaram durante a cópia em {}; feche o Delta e rode de novo", path.display())]
    SourceChanged { path: PathBuf },
    #[error("não foi possível encerrar o Delta que servia a cópia (processo {pid})")]
    Headless { pid: u32 },
    #[error("a importação do Delta foi interrompida")]
    Cancelled,
    #[error("a importação do Delta requer o sandbox do macOS")]
    UnsupportedPlatform,
    /// A pasta de dados, ou um arquivo dela, não pôde ser lida.
    #[error("não foi possível ler os dados do Delta em {}: {source}", path.display())]
    DataDir { path: PathBuf, source: io::Error },
    #[error("não foi possível ler a lista de processos em {}: {source}", path.display())]
    ProcessList { path: PathBuf, source: io::Error },
    /// O `current-user` não aponta uma conta com banco.
    #[error("{} não aponta uma conta do Delta com o data.sqlite", path.display())]
    Account { path: PathBuf },
    /// A cópia falhou.
    #[error("não foi possível copiar {}: {source}", path.display())]
    Copy { path: PathBuf, source: io::Error },
    #[error("não foi possível apagar a pasta temporária do Delta em {}: {source}", path.display())]
    Cleanup { path: PathBuf, source: io::Error },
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
    #[error("não foi possível resolver os agentes do workspace de destino: {0}")]
    Destination(#[from] crate::RuntimeError),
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
pub fn dry_run(
    settings: &DeltaImportSettings,
    cancel: &CancellationToken,
) -> Result<Report, DeltaImportError> {
    Ok(Report::of(&read_copy(settings, cancel)?))
}

/// Copia, lê todas as threads pelo CLI do Delta no sandbox e devolve o que ele leu, para a
/// gravação no Trama (#192). A cópia sai no fim, inclusive num erro.
pub fn read_copy(
    settings: &DeltaImportSettings,
    cancel: &CancellationToken,
) -> Result<Export, DeltaImportError> {
    #[cfg(feature = "test-support")]
    if let Some(file) = std::env::var_os(PROCESSES_FILE_VAR) {
        let simulated = processes_from_file(Path::new(&file))?;
        return read(
            settings,
            |root| open_on(&simulated, root),
            &std::env::temp_dir(),
            cancel,
        );
    }
    read(
        settings,
        |root| open_on(&running_processes(), root),
        &std::env::temp_dir(),
        cancel,
    )
}

/// Os processos do arquivo simulado dos testes do CLI.
pub fn processes_from_file(file: &Path) -> Result<Vec<ProcessInfo>, DeltaImportError> {
    #[derive(serde::Deserialize)]
    struct Listed {
        pid: u32,
        #[serde(default)]
        exe: Option<PathBuf>,
        #[serde(default)]
        cmd: Vec<String>,
        #[serde(default)]
        cwd: Option<PathBuf>,
    }
    let list_error = |source| DeltaImportError::ProcessList {
        path: file.to_path_buf(),
        source,
    };
    let bytes = std::fs::read(file).map_err(list_error)?;
    let listed: Vec<Listed> = serde_json::from_slice(&bytes)
        .map_err(|error| list_error(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    Ok(listed
        .into_iter()
        .map(|process| ProcessInfo {
            pid: process.pid,
            exe: process.exe,
            cmd: process.cmd.into_iter().map(Into::into).collect(),
            cwd: process.cwd,
        })
        .collect())
}

/// A prévia com a inspeção de processos injetada e a cópia em `temp_parent`.
pub fn dry_run_with(
    settings: &DeltaImportSettings,
    detect: impl Fn(&Path) -> Option<u32>,
    temp_parent: &Path,
) -> Result<Report, DeltaImportError> {
    let exported = read(settings, detect, temp_parent, &CancellationToken::new())?;
    Ok(Report::of(&exported))
}

fn read(
    settings: &DeltaImportSettings,
    detect: impl Fn(&Path) -> Option<u32>,
    temp_parent: &Path,
    cancel: &CancellationToken,
) -> Result<Export, DeltaImportError> {
    if !cfg!(target_os = "macos") {
        return Err(DeltaImportError::UnsupportedPlatform);
    }
    let root = settings
        .data_dir
        .canonicalize()
        .map_err(|source| DeltaImportError::DataDir {
            path: settings.data_dir.clone(),
            source,
        })?;
    if let Some(pid) = detect(&root) {
        return Err(DeltaImportError::DeltaOpen { root, pid });
    }
    if cancel.is_cancelled() {
        return Err(DeltaImportError::Cancelled);
    }
    let staged = StagedCopy::create_in(&root, temp_parent)?;
    let exported = (|| {
        if let Some(pid) = detect(&root) {
            return Err(DeltaImportError::DeltaOpenedDuringCopy { root, pid });
        }
        let cli = SandboxedDelta::new(
            &settings.executable,
            staged.root(),
            &staged.output_dir(),
            &root,
        )?
        .with_cancellation(cancel.clone());
        let exported = export(&cli);
        processes::stop_serving(staged.root())?;
        let mut exported = exported?;
        exported.read_images(&staged.account_dir().join(DATABASE));
        Ok(exported)
    })();
    staged.close()?;
    exported
}
