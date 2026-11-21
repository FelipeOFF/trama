//! O que os comandos das extensões (`skills`, `hooks`, `plugins` e `mcp`, I44) dividem com os
//! outros que leem o diretório atual: o runtime da instância com o diretório atual, os avisos no
//! stderr e a saída no stdout.

use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;

use trama_runtime::{Instance, Runtime, RuntimeError};

/// Por que o comando não chegou ao runtime ou ao diretório atual.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error(transparent)]
    CurrentDir(#[from] CurrentDirError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// Por que o comando não leu o diretório atual.
#[derive(Debug, thiserror::Error)]
#[error("não foi possível ler o diretório atual: {0}")]
pub struct CurrentDirError(io::Error);

/// O runtime da instância e o diretório atual.
pub async fn open() -> Result<(Runtime, PathBuf), OpenError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = current_dir()?;
    Ok((runtime, dir))
}

/// O diretório atual.
pub fn current_dir() -> Result<PathBuf, CurrentDirError> {
    std::env::current_dir().map_err(CurrentDirError)
}

/// Uma linha `aviso:` no stderr para cada problema.
pub fn warn(problems: impl IntoIterator<Item = impl Display>) {
    let mut err = io::stderr().lock();
    for problem in problems {
        let _ = writeln!(err, "aviso: {problem}");
    }
}

/// Escreve o texto no stdout.
pub fn print(text: &str) {
    let mut out = io::stdout().lock();
    // Um stdout fechado, como num pipe, não muda o desfecho.
    let _ = out.write_all(text.as_bytes());
    let _ = out.flush();
}
