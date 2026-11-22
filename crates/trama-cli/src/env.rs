//! O `trama env add|list|path|remove` (R21, J46): os ambientes remotos nas settings da instância
//! e do workspace, o caminho do checkout de cada workspace e o estado de cada um. Nenhum comando
//! conecta ao ambiente.

use std::fmt::Write as _;
use std::io::{self, Write};

use jiff::tz::TimeZone;
use serde_json::{Map, Value};
use trama_core::Timestamp;
use trama_runtime::RuntimeError;
use trama_runtime::environments::{Environment, EnvironmentName, Environments};

use crate::args::{EnvAddArgs, EnvArgs, EnvCommand, EnvKind};
use crate::extensions::{self, OpenError};
use crate::output;

/// Por que o comando não terminou.
#[derive(Debug, thiserror::Error)]
enum EnvError {
    #[error(transparent)]
    Open(#[from] OpenError),
    #[error("{0}")]
    Usage(String),
}

impl From<RuntimeError> for EnvError {
    fn from(error: RuntimeError) -> Self {
        Self::Open(error.into())
    }
}

impl EnvError {
    const fn status(&self) -> u8 {
        match self {
            Self::Usage(_) => output::USAGE,
            Self::Open(OpenError::Runtime(error)) if error.is_usage() => output::USAGE,
            Self::Open(_) => output::FAILED,
        }
    }
}

/// Roda o comando e devolve o código de saída do processo.
pub async fn run(args: EnvArgs) -> u8 {
    let ran = match args.command {
        EnvCommand::Add(add) => added(add).await,
        EnvCommand::List => list().await,
        EnvCommand::Path { name, path } => pathed(&name, &path).await,
        EnvCommand::Remove { name } => removed(&name).await,
    };
    match ran {
        Ok(text) => {
            extensions::print(&text);
            output::COMPLETED
        }
        Err(error) => {
            let _ = writeln!(io::stderr(), "erro: {error}");
            error.status()
        }
    }
}

/// A declaração do ambiente que o `trama env add` grava.
fn declaration(args: &EnvAddArgs) -> Result<Map<String, Value>, EnvError> {
    let mut fields = Map::new();
    let (kind, field) = match args.kind {
        EnvKind::Ssh => ("ssh", "destination"),
        EnvKind::Docker => ("docker", "container"),
        EnvKind::Devcontainer => ("devcontainer", "devcontainer_path"),
    };
    fields.insert("kind".to_owned(), Value::from(kind));
    fields.insert(field.to_owned(), Value::from(args.target.as_str()));
    match (&args.docker_command, args.kind) {
        (Some(command), EnvKind::Docker) => {
            fields.insert("docker_command".to_owned(), Value::from(command.as_str()));
        }
        (Some(_), _) => {
            return Err(EnvError::Usage(
                "o --docker-command só vale num ambiente docker".to_owned(),
            ));
        }
        (None, _) => {}
    }
    Ok(fields)
}

async fn added(args: EnvAddArgs) -> Result<String, EnvError> {
    let declaration = declaration(&args)?;
    let (runtime, dir) = extensions::open().await?;
    let file = runtime
        .add_environment(dir, args.workspace, &args.name, declaration)
        .await?;
    Ok(format!(
        "ok: o ambiente `{}` está em {}\n",
        args.name,
        file.display()
    ))
}

async fn pathed(name: &EnvironmentName, path: &str) -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    let root = runtime.set_environment_path(dir, name, path).await?;
    Ok(format!(
        "ok: no ambiente `{name}`, o checkout do workspace em {} fica em {path}\n",
        root.display()
    ))
}

async fn removed(name: &EnvironmentName) -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    let removed = runtime.remove_environment(dir, name).await?;
    let mut text = String::new();
    for file in &removed.files {
        let _ = writeln!(text, "ok: o ambiente `{name}` saiu de {}", file.display());
    }
    if removed.state {
        let _ = writeln!(text, "ok: o estado do ambiente `{name}` saiu do banco");
    }
    if removed.credential {
        let _ = writeln!(text, "ok: a credencial env:{name} foi apagada");
    }
    Ok(text)
}

async fn list() -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    let found = runtime.environments(dir).await?;
    extensions::warn(&found.warnings);
    Ok(table(&found, &TimeZone::system()))
}

/// Uma linha por ambiente, com o tipo, o destino ou o container, o último teste, se a chave do
/// host foi aceita e o caminho no workspace atual, em colunas.
fn table(found: &Environments, zone: &TimeZone) -> String {
    if found.environments.is_empty() {
        return "nenhum ambiente nas settings.\n".to_owned();
    }
    let mut rows = vec![
        [
            "NOME",
            "TIPO",
            "DESTINO",
            "ÚLTIMO TESTE",
            "CHAVE DO HOST",
            "CAMINHO",
        ]
        .map(str::to_owned),
    ];
    rows.extend(
        found
            .environments
            .iter()
            .map(|environment| row(environment, zone)),
    );
    let mut widths = [0; 6];
    for row in &rows {
        for (width, cell) in widths.iter_mut().zip(row) {
            *width = (*width).max(cell.chars().count());
        }
    }
    let mut text = String::new();
    for row in &rows {
        let mut line = String::new();
        for (cell, width) in row.iter().zip(widths) {
            let _ = write!(line, "{cell:<width$}  ");
        }
        let _ = writeln!(text, "{}", line.trim_end());
    }
    text
}

fn row(environment: &Environment, zone: &TimeZone) -> [String; 6] {
    [
        environment.name.to_string(),
        environment.location.kind().name().to_owned(),
        environment.location.target().unwrap_or_default().to_owned(),
        environment
            .last_tested_at
            .map(|at| local_time(at, zone))
            .unwrap_or_default(),
        if environment.host_key.is_some() {
            "aceita"
        } else {
            "não aceita"
        }
        .to_owned(),
        environment.path.clone().unwrap_or_default(),
    ]
}

/// O instante no fuso de quem roda o `trama`, como `2026-11-18 15:04`.
fn local_time(at: Timestamp, zone: &TimeZone) -> String {
    jiff::Timestamp::from_millisecond(at.as_millis()).map_or_else(
        |_| at.as_millis().to_string(),
        |at| {
            at.to_zoned(zone.clone())
                .strftime("%Y-%m-%d %H:%M")
                .to_string()
        },
    )
}
