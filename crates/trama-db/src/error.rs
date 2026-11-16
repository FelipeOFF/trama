use trama_core::IdError;

/// Erros do banco local.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    /// O banco foi gravado por uma versão mais nova do Trama; o arquivo não foi alterado.
    #[error(
        "o banco tem schema na versão {found}, mais nova que a {supported} que este binário conhece"
    )]
    SchemaTooNew {
        /// A versão de schema gravada no banco.
        found: u32,
        /// A última versão de schema que este binário conhece.
        supported: u32,
    },
    /// Um pragma da conexão não ficou com o valor exigido.
    #[error("a conexão não aceitou {pragma} = {expected}; ficou {actual}")]
    Pragma {
        /// O pragma configurado.
        pragma: &'static str,
        /// O valor exigido.
        expected: &'static str,
        /// O valor que a SQLite devolveu.
        actual: String,
    },
    /// Um id gravado no banco não é um UUID v4 de 16 bytes.
    #[error("o id gravado no banco é inválido: {0}")]
    InvalidId(#[from] IdError),
    /// Erro da SQLite.
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
}
