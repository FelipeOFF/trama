use std::path::PathBuf;

use trama_core::FileId;

/// Erros da árvore e da leitura do disco.
#[derive(Debug, thiserror::Error)]
pub enum SyncError {
    /// A snapshot would persist content protected by the active redaction rules.
    #[error("A versão do turno contém um segredo protegido e não pôde ser gravada.")]
    ProtectedContent,
    /// O disco não pôde ser lido; nada foi importado.
    #[error("não foi possível ler {path}: {reason}")]
    Disk {
        /// O caminho que falhou.
        path: PathBuf,
        /// O erro do sistema.
        reason: String,
    },
    /// O disco não pôde ser escrito.
    #[error("não foi possível escrever {path}: {reason}")]
    Write {
        /// O caminho que falhou.
        path: PathBuf,
        /// O erro do sistema.
        reason: String,
    },
    /// Um caminho do checkout não é UTF-8, e a árvore só guarda caminhos em UTF-8.
    #[error("o caminho {path} não é UTF-8")]
    NonUtf8Path { path: PathBuf },
    /// O documento da árvore não pôde ser lido ou editado.
    #[error("o documento da árvore é inválido: {0}")]
    Document(String),
    /// O `git` não pôde ler o repositório; nada foi importado.
    #[error("o git {command} falhou: {reason}")]
    Git {
        /// O subcomando do git que falhou.
        command: String,
        /// A mensagem do git ou do sistema.
        reason: String,
    },
    /// Uma edição citou um arquivo que não existe na árvore.
    #[error("o arquivo {0} não existe na árvore")]
    UnknownFile(FileId),
}

impl SyncError {
    /// O disco não pôde ser escrito em `path`, pelo motivo de `error`.
    pub fn write(path: &std::path::Path, error: impl ToString) -> Self {
        Self::Write {
            path: path.to_path_buf(),
            reason: error.to_string(),
        }
    }
}

impl From<automerge::AutomergeError> for SyncError {
    fn from(error: automerge::AutomergeError) -> Self {
        Self::Document(error.to_string())
    }
}
