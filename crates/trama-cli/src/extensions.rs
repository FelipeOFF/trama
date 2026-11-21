//! O que os comandos das extensões (`skills`, `hooks`, `plugins` e `mcp`, I44) dividem: o runtime
//! da instância com o diretório atual, os avisos no stderr e a saída no stdout.

use std::fmt::Display;
use std::io::{self, Write};
use std::path::PathBuf;

use trama_runtime::{Instance, Runtime, RuntimeError};

/// Por que o comando não chegou ao runtime ou ao diretório atual.
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

/// O runtime da instância e o diretório atual.
pub async fn open() -> Result<(Runtime, PathBuf), OpenError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(OpenError::CurrentDir)?;
    Ok((runtime, dir))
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
