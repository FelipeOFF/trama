//! O diretório da instância (H05): o banco, as credenciais e o que mais a instância guarda.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use trama_core::ThreadId;

use crate::RuntimeError;
use crate::settings;

/// A variável que troca o diretório da instância inteiro.
pub const HOME_VAR: &str = "TRAMA_HOME";

/// O diretório da instância dentro da pasta home, quando `TRAMA_HOME` não está definida.
const DEFAULT_DIR: &str = ".trama";

/// O arquivo do banco dentro do diretório da instância.
const DATABASE: &str = "trama.db";

/// O diretório das instalações dos agentes externos dentro do diretório da instância.
const AGENTS: &str = "agents";

/// O diretório dos arquivos das threads dentro do diretório da instância.
const THREAD_FILES: &str = "files";

/// O diretório dos transcripts das threads, no formato do Claude Code, dentro do diretório da
/// instância.
const TRANSCRIPTS: &str = "transcripts";

/// O diretório das pastas gerenciadas dos workspaces virtuais dentro do diretório da instância.
const WORKSPACES: &str = "workspaces";

/// The folders of the threads without a project inside the instance directory (#155).
const THREADS: &str = "threads";

/// Uma instalação do Trama com o seu próprio banco: o diretório onde ela guarda tudo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Instance {
    dir: PathBuf,
}

impl Instance {
    /// A instância no diretório dado.
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// A instância do processo: `TRAMA_HOME` quando definida e não vazia, senão `~/.trama`.
    pub fn from_env() -> Result<Self, RuntimeError> {
        Self::resolve(std::env::var_os(HOME_VAR), std::env::home_dir())
    }

    /// A instância de `trama_home` quando ela não é vazia, senão a de `.trama` dentro de `home`.
    pub fn resolve(
        trama_home: Option<OsString>,
        home: Option<PathBuf>,
    ) -> Result<Self, RuntimeError> {
        if let Some(dir) = trama_home.filter(|dir| !dir.is_empty()) {
            return Ok(Self::at(dir));
        }
        home.filter(|home| !home.as_os_str().is_empty())
            .map(|home| Self::at(home.join(DEFAULT_DIR)))
            .ok_or(RuntimeError::NoHome)
    }

    /// O diretório da instância.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// O arquivo do banco da instância, `trama.db`.
    pub fn database(&self) -> PathBuf {
        self.dir.join(DATABASE)
    }

    /// O arquivo das settings da instância, `settings.json`.
    pub fn settings(&self) -> PathBuf {
        self.dir.join(settings::FILE_NAME)
    }

    /// Onde ficam as pastas gerenciadas dos workspaces virtuais, uma por workspace (K32).
    pub fn workspaces(&self) -> PathBuf {
        self.dir.join(WORKSPACES)
    }

    /// Where the folders of the threads without a project live, one per thread (#155, L42):
    /// `threads/<thread>` in the instance directory.
    pub fn threads(&self) -> PathBuf {
        self.dir.join(THREADS)
    }

    /// Onde ficam as instalações dos agentes externos, como a do Claude Agent.
    pub fn agents(&self) -> PathBuf {
        self.dir.join(AGENTS)
    }

    /// Onde ficam os arquivos da thread, como as imagens que um servidor MCP devolveu (I33) e
    /// os textos de hook acima do limite: `files/<thread>` no diretório da instância.
    pub fn thread_files(&self, thread: ThreadId) -> PathBuf {
        self.dir.join(THREAD_FILES).join(thread.to_string())
    }

    /// O JSONL da thread no formato do Claude Code, o `transcript_path` dos hooks (I20):
    /// `transcripts/<thread>.jsonl` no diretório da instância.
    pub fn transcript(&self, thread: ThreadId) -> PathBuf {
        self.dir.join(TRANSCRIPTS).join(format!("{thread}.jsonl"))
    }

    /// Cria o diretório da instância, se falta, só com permissão do dono: as credenciais ficam
    /// nele.
    pub(crate) fn prepare(&self) -> Result<(), RuntimeError> {
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&self.dir)
            .map_err(|source| RuntimeError::InstanceDir {
                path: self.dir.clone(),
                source,
            })
    }
}
