use std::io;
use std::path::PathBuf;

use trama_db::DbError;

/// Erros do runtime.
#[derive(Debug, thiserror::Error)]
pub enum RuntimeError {
    /// Nem `TRAMA_HOME` nem a pasta home dizem onde fica a instância.
    #[error("não foi possível achar o diretório da instância do Trama: defina TRAMA_HOME ou HOME")]
    NoHome,
    /// O diretório da instância não pôde ser criado.
    #[error("não foi possível criar o diretório da instância {}: {source}", path.display())]
    InstanceDir { path: PathBuf, source: io::Error },
    /// A thread dona do banco não pôde ser iniciada.
    #[error("não foi possível iniciar a thread do banco: {0}")]
    DbThread(io::Error),
    /// O banco recusou a operação.
    #[error(transparent)]
    Db(#[from] DbError),
    /// O runtime parou antes de terminar a operação, como a thread do banco que caiu.
    #[error("o runtime parou antes de terminar a operação")]
    Stopped,
}
