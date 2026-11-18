//! O comando que sobe o processo do agente.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// A variável de ambiente que aponta um executável próprio do Claude Agent, por caminho absoluto.
pub const EXECUTABLE_ENV: &str = "TRAMA_CLAUDE_ACP_EXECUTABLE";

/// O programa do agente e os argumentos com que ele sobe.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentCommand {
    pub program: PathBuf,
    pub args: Vec<OsString>,
}

impl AgentCommand {
    /// O programa, sem argumentos.
    pub fn new(program: impl Into<PathBuf>) -> Self {
        AgentCommand {
            program: program.into(),
            args: Vec::new(),
        }
    }

    /// Mais um argumento no fim.
    pub fn arg(mut self, arg: impl Into<OsString>) -> Self {
        self.args.push(arg.into());
        self
    }

    /// O executável que [`EXECUTABLE_ENV`] aponta no ambiente de lançamento, se ela existe.
    pub fn from_env() -> Result<Option<Self>, RelativeExecutable> {
        std::env::var_os(EXECUTABLE_ENV)
            .map(|value| Self::from_override(&value))
            .transpose()
    }

    /// O executável com o valor de [`EXECUTABLE_ENV`]; só um caminho absoluto é aceito.
    pub fn from_override(value: &OsStr) -> Result<Self, RelativeExecutable> {
        let path = Path::new(value);
        if path.is_absolute() {
            Ok(AgentCommand::new(path))
        } else {
            Err(RelativeExecutable(path.to_owned()))
        }
    }
}

/// O valor de [`EXECUTABLE_ENV`] não é um caminho absoluto.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{EXECUTABLE_ENV} precisa ser um caminho absoluto, e não `{}`", .0.display())]
pub struct RelativeExecutable(pub PathBuf);
