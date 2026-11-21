//! O `trama secret`: o cofre de segredos com nome (I51, I54, I55, I57). Nenhum comando mostra um
//! valor.

use std::fmt::Write as _;
use std::io::{self, Write};
use std::path::Path;

use trama_runtime::secrets::{Kept, SecretEntry, SecretError, SecretName, Secrets};
use trama_runtime::{Instance, Options, Runtime, RuntimeError};

use crate::args::{SecretArgs, SecretCommand};
use crate::{output, secret};

/// Por que o `trama secret` não terminou.
#[derive(Debug, thiserror::Error)]
enum VaultError {
    #[error("não foi possível ler o valor: {0}")]
    Stdin(io::Error),
    #[error("interrompido")]
    Interrupted,
    #[error(transparent)]
    Secret(#[from] SecretError),
    #[error(transparent)]
    Runtime(#[from] RuntimeError),
    #[error("não foi possível ler o diretório atual: {0}")]
    CurrentDir(io::Error),
}

impl VaultError {
    const fn status(&self) -> u8 {
        match self {
            Self::Interrupted => output::CANCELLED,
            Self::Secret(error) if error.is_usage() => output::USAGE,
            Self::Runtime(error) if error.is_usage() => output::USAGE,
            _ => output::FAILED,
        }
    }
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: SecretArgs) -> u8 {
    let secrets = match Instance::from_env() {
        Ok(instance) => Secrets::new(instance, &Options::default()),
        Err(error) => return failed(&VaultError::Runtime(error)),
    };
    let result = match args.command {
        SecretCommand::Set { name } => set(&secrets, &name).await,
        SecretCommand::List => list(&secrets).await,
        SecretCommand::Remove { name } => remove(&secrets, &name).await,
        SecretCommand::Import { file } => import(&secrets, &file).await,
        SecretCommand::Allow { name } => allow(&name).await,
    };
    match result {
        Ok(shown) => {
            let mut out = io::stdout().lock();
            let _ = out.write_all(shown.as_bytes());
            let _ = out.flush();
            output::COMPLETED
        }
        Err(error) => failed(&error),
    }
}

fn failed(error: &VaultError) -> u8 {
    let _ = writeln!(io::stderr(), "erro: {error}");
    error.status()
}

async fn set(secrets: &Secrets, name: &SecretName) -> Result<String, VaultError> {
    let value = secret::read(&format!("Valor de {name}"))
        .await
        .map_err(VaultError::Stdin)?
        .ok_or(VaultError::Interrupted)?;
    let kept = secrets.set(name, &value).await?;
    if std::env::var_os(name.as_str()).is_some_and(|value| !value.is_empty()) {
        let _ = writeln!(
            io::stderr(),
            "· a variável {name} do ambiente passa na frente do cofre"
        );
    }
    Ok(match kept {
        Kept::Value => format!("{name}: segredo guardado no cofre.\n"),
        Kept::Reference(reference) => {
            format!("{name}: referência {reference} do 1Password guardada no cofre.\n")
        }
    })
}

async fn remove(secrets: &Secrets, name: &SecretName) -> Result<String, VaultError> {
    Ok(if secrets.remove(name).await? {
        format!("{name}: segredo removido do cofre.\n")
    } else {
        format!("{name}: nenhum segredo guardado no cofre.\n")
    })
}

async fn import(secrets: &Secrets, file: &Path) -> Result<String, VaultError> {
    let imported = secrets.import(file).await?;
    let kept = names(imported.kept.iter().map(|(name, _)| name));
    let mut text = match imported.kept.len() {
        0 => format!("nenhuma variável com valor em {}.\n", file.display()),
        1 => format!("1 segredo guardado no cofre: {kept}.\n"),
        count => format!("{count} segredos guardados no cofre: {kept}.\n"),
    };
    if !imported.empty.is_empty() {
        let empty = names(imported.empty.iter());
        let _ = writeln!(text, "sem valor, ficaram de fora: {empty}.");
    }
    Ok(text)
}

async fn allow(name: &SecretName) -> Result<String, VaultError> {
    let runtime = Runtime::open(Instance::from_env()?).await?;
    let dir = std::env::current_dir().map_err(VaultError::CurrentDir)?;
    let root = runtime.allow_secret(dir, name).await?;
    Ok(format!(
        "{name}: segredo liberado para o workspace em {}.\n",
        root.display()
    ))
}

/// Os nomes separados por vírgula.
fn names<'a>(names: impl Iterator<Item = &'a SecretName>) -> String {
    names.map(SecretName::as_str).collect::<Vec<_>>().join(", ")
}

async fn list(secrets: &Secrets) -> Result<String, VaultError> {
    let entries = secrets.list().await?;
    if entries.is_empty() {
        return Ok("nenhum segredo no cofre nem em `secrets` nas settings.\n".to_owned());
    }
    let width = entries
        .iter()
        .map(|entry| entry.name.as_str().len())
        .max()
        .unwrap_or_default();
    let mut text = String::new();
    for entry in &entries {
        let _ = writeln!(text, "{:<width$}  {}", entry.name.as_str(), describe(entry));
    }
    Ok(text)
}

/// O estado do segredo, sem o valor, e o que muda o uso dele.
fn describe(entry: &SecretEntry) -> String {
    let mut text = match &entry.kept {
        None => "pendente".to_owned(),
        Some(Kept::Value) => "guardado".to_owned(),
        Some(Kept::Reference(reference)) => reference.clone(),
    };
    if !entry.options.redact {
        text.push_str(" · sem redação");
    }
    if !entry.options.workspaces.is_empty() {
        let _ = write!(
            text,
            " · liberado em {}",
            entry.options.workspaces.join(", ")
        );
    }
    if entry.in_environment {
        text.push_str(" · o ambiente passa na frente");
    }
    if let Some(description) = &entry.options.description {
        let _ = write!(text, " — {description}");
    }
    text
}
