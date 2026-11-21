//! O `trama settings check`: confere as settings da instância e do workspace atual sem rodar
//! turno (H44).

use std::io::{self, Write};

use trama_runtime::{Instance, Runtime, RuntimeError, SettingsCheck};

use crate::args::{SettingsArgs, SettingsCommand};
use crate::output;

/// Por que o `trama settings check` não conferiu as settings.
#[derive(Debug, thiserror::Error)]
enum CheckError {
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
}

impl CheckError {
    /// O código de saída: settings que não valem são erro de uso.
    const fn status(&self) -> u8 {
        match self {
            Self::Runtime(error) if error.is_usage() => output::USAGE,
            Self::CurrentDir(_) | Self::Runtime(_) => output::FAILED,
        }
    }
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: SettingsArgs) -> u8 {
    let SettingsCommand::Check = args.command;
    match check().await {
        Ok(check) => report(&check, &mut io::stdout().lock(), &mut io::stderr().lock()),
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            error.status()
        }
    }
}

/// Confere as settings da instância e as do workspace do diretório atual, quando ele está num.
async fn check() -> Result<SettingsCheck, CheckError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(CheckError::CurrentDir)?;
    let workspace = runtime.existing_workspace(&dir).await?;
    let workspace = workspace.map(|opened| opened.workspace.id);
    Ok(runtime.check_settings(workspace).await?)
}

/// Mostra cada problema e cada aviso no stderr, e cada arquivo conferido no stdout quando não há
/// problema, e devolve o código de saída: 0 quando as settings valem, mesmo com avisos, e 2 com
/// algum problema.
fn report(check: &SettingsCheck, out: &mut impl Write, err: &mut impl Write) -> u8 {
    for problem in &check.problems {
        let _ = writeln!(err, "erro: {problem}");
    }
    for warning in &check.warnings {
        let _ = writeln!(err, "aviso: {warning}");
    }
    for problem in &check.skill_problems {
        let _ = writeln!(err, "aviso: skill em {problem}");
    }
    if !check.problems.is_empty() {
        return output::USAGE;
    }
    for file in &check.files {
        let state = if file.exists() { "ok" } else { "sem arquivo" };
        let _ = writeln!(out, "{state}: {}", file.display());
    }
    output::COMPLETED
}
