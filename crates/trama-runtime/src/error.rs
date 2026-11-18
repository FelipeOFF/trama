use std::io;
use std::path::PathBuf;

use trama_core::{ThreadId, TurnId};
use trama_db::DbError;

use crate::SettingsError;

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
    /// A thread já tem um turno aberto, e o prompt é recusado sem entrar na fila.
    #[error("a thread {thread} já tem um turno aberto ({turn}); espere ele terminar")]
    TurnOpen { thread: ThreadId, turn: TurnId },
    /// O runtime parou antes de terminar a operação, como a thread do banco que caiu.
    #[error("o runtime parou antes de terminar a operação")]
    Stopped,
    /// As settings da instância ou do workspace não puderam ser lidas.
    #[error(transparent)]
    Settings(#[from] SettingsError),
    /// O provider não é um da M3a, o Claude Agent nem um custom das settings.
    #[error(
        "o provider `{provider}` não existe: use anthropic, openai, chatgpt, google, grok, \
         copilot, openrouter, opencode, opencode-go, claude-agent ou um provider custom das \
         settings"
    )]
    UnknownProvider { provider: String },
    /// O modelo não está no catálogo do provider.
    #[error("o modelo `{model}` não está no catálogo do provider `{provider}`")]
    UnknownModel { provider: String, model: String },
}

impl RuntimeError {
    /// Se o erro é de uso: um provider ou um modelo que não existe, ou settings que não valem.
    pub const fn is_usage(&self) -> bool {
        matches!(
            self,
            Self::UnknownProvider { .. }
                | Self::UnknownModel { .. }
                | Self::Settings(SettingsError::Malformed { .. } | SettingsError::Invalid { .. })
        )
    }
}
