use std::io;
use std::path::PathBuf;

use trama_acp::RelativeExecutable;
use trama_core::{ThreadId, TurnId};
use trama_db::DbError;
use trama_llm::credentials::CredentialError;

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
    /// A thread está arquivada e não aceita prompt até ser desarquivada (D10).
    #[error("a thread {thread} está arquivada e não aceita prompt até ser desarquivada")]
    ThreadArchived { thread: ThreadId },
    /// O caminho registrado do checkout da thread não existe mais (D05).
    #[error(
        "a thread {thread} não aceita prompt: o checkout dela não existe mais em {}; abra o \
         checkout no caminho novo",
        root.display()
    )]
    CheckoutUnavailable { thread: ThreadId, root: PathBuf },
    /// A thread já tem um turno aberto. Até a fila (H08), o prompt é recusado.
    #[error("a thread {thread} já tem um turno aberto ({turn}); espere ele terminar")]
    TurnOpen { thread: ThreadId, turn: TurnId },
    /// As credenciais guardadas não puderam ser lidas ou gravadas.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
    /// O Claude Agent não subiu, não instalou ou não atendeu o pedido.
    #[error(transparent)]
    Agent(#[from] trama_acp::Error),
    /// `TRAMA_CLAUDE_ACP_EXECUTABLE` não aponta um caminho absoluto.
    #[error(transparent)]
    AgentExecutable(#[from] RelativeExecutable),
    /// O runtime parou antes de terminar a operação, como a thread do banco que caiu.
    #[error("o runtime parou antes de terminar a operação")]
    Stopped,
}
