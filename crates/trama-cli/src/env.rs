//! O `trama env add|list|path|remove|test|disconnect` (R21, J06, J31, J46): os ambientes remotos
//! nas settings da instância e do workspace, o caminho do checkout de cada workspace e o estado de
//! cada um. Só o `test` conecta, e só ele aceita a chave do host, num terminal; o `disconnect` e o
//! `remove` fecham a conexão mestra.

use std::fmt::Write as _;
use std::io::{self, Write};

use jiff::tz::TimeZone;
use serde_json::{Map, Value};
use trama_core::Timestamp;
use trama_runtime::RuntimeError;
use trama_runtime::environments::{
    Acceptance, Environment, EnvironmentKind, EnvironmentName, Environments,
};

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
    /// O teste parou antes de conectar, como sem terminal para confirmar a chave.
    #[error("{0}")]
    Failed(String),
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
            Self::Open(_) | Self::Failed(_) => output::FAILED,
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
        EnvCommand::Test { name } => tested(&name).await,
        EnvCommand::Disconnect { name } => disconnected(&name).await,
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

async fn disconnected(name: &EnvironmentName) -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    Ok(if runtime.disconnect_environment(dir, name).await? {
        format!("ok: a conexão com o ambiente `{name}` foi fechada\n")
    } else {
        format!("nenhuma conexão aberta com o ambiente `{name}`\n")
    })
}

/// Confere a chave do host de um ambiente ssh, aceita só com a confirmação num terminal, e
/// conecta, com o envio do `trama-remote` e o `initialize`.
async fn tested(name: &EnvironmentName) -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    let found = runtime.environments(dir.clone()).await?;
    let Some(environment) = found.named(name.as_str()) else {
        return Err(RuntimeError::UnknownEnvironment {
            name: name.to_string(),
        }
        .into());
    };
    if environment.location.kind() == EnvironmentKind::Ssh {
        let check = runtime.scan_host_key(dir.clone(), name).await?;
        let mut shown = format!(
            "chave do host de `{name}`: {}\na chave {} no ~/.ssh/known_hosts\n",
            check.key,
            if check.in_known_hosts {
                "já está"
            } else {
                "não está"
            }
        );
        match check.accepted {
            Acceptance::Same => shown.push_str("é a chave já aceita\n"),
            Acceptance::Different => {
                shown.push_str("atenção: a chave é diferente da que foi aceita antes\n");
            }
            Acceptance::None => {}
        }
        extensions::print(&shown);
        if check.accepted != Acceptance::Same {
            confirm(name).await?;
            runtime
                .accept_host_key(dir.clone(), name, &check.key)
                .await?;
        }
    }
    let tested = runtime.test_environment(dir, name).await?;
    extensions::warn(tested.warning.iter());
    Ok(format!(
        "ok: o ambiente `{name}` responde: trama-remote {} em {}{}\n",
        tested.version,
        tested.platform,
        if tested.uploaded {
            ", enviado agora"
        } else {
            ""
        }
    ))
}

/// A confirmação da chave do host, só num terminal.
async fn confirm(name: &EnvironmentName) -> Result<(), EnvError> {
    if !crate::terminal::interactive() {
        return Err(EnvError::Failed(format!(
            "a chave do host de `{name}` não foi aceita: a confirmação precisa de um terminal; \
             rode `trama env test {name}` num terminal"
        )));
    }
    {
        let mut err = io::stderr().lock();
        let _ = write!(err, "Aceitar esta chave para `{name}`? [s/N] ");
        let _ = err.flush();
    }
    let answer = tokio::task::spawn_blocking(|| {
        let mut line = String::new();
        io::stdin().read_line(&mut line).map(|_| line)
    })
    .await
    .ok()
    .and_then(Result::ok)
    .unwrap_or_default();
    if matches!(
        answer.trim().to_lowercase().as_str(),
        "s" | "sim" | "y" | "yes"
    ) {
        Ok(())
    } else {
        Err(EnvError::Failed(format!(
            "a chave do host de `{name}` não foi aceita"
        )))
    }
}

async fn list() -> Result<String, EnvError> {
    let (runtime, dir) = extensions::open().await?;
    let found = runtime.environments(dir).await?;
    extensions::warn(&found.warnings);
    let mut connected = Vec::new();
    for environment in &found.environments {
        connected.push(runtime.environment_connected(environment).await);
    }
    Ok(table(&found, &connected, &TimeZone::system()))
}

/// Uma linha por ambiente, com o tipo, o destino ou o container, o último teste, se a chave do
/// host foi aceita, o caminho no workspace atual e se a conexão mestra está aberta, em colunas.
fn table(found: &Environments, connected: &[Option<bool>], zone: &TimeZone) -> String {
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
            "CONEXÃO",
        ]
        .map(str::to_owned),
    ];
    rows.extend(
        found
            .environments
            .iter()
            .zip(connected)
            .map(|(environment, connected)| row(environment, *connected, zone)),
    );
    let mut widths = [0; 7];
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

fn row(environment: &Environment, connected: Option<bool>, zone: &TimeZone) -> [String; 7] {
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
        match connected {
            Some(true) => "aberta",
            Some(false) => "fechada",
            None => "-",
        }
        .to_owned(),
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
