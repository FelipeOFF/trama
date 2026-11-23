//! Os ambientes de um turno ACP (R14, J37 e o ajuste a da spec): o que o prompt de um turno que
//! cita um ambiente remoto leva ao agente.
//!
//! Com o `trama-env` na sessão, o prompt cita os ambientes, manda usar as tools dele e leva o bloco
//! de ambientes do turno, o mesmo do turno de provider. Sem ele, num agente que não anuncia o MCP
//! stdio ou numa sessão viva aberta sem ele num agente que não a retoma, o agente recebe o
//! `ssh_config` do turno, com um apelido `trama-<nome>` por ambiente SSH sobre o socket da mestra,
//! e o `docker exec` de cada container. O arquivo não leva senha, chave nem valor de
//! `environments.<nome>.env`, e some quando o turno acaba, inclusive na falha e no cancelamento.
//! As chamadas por ele não passam pelo Trama: não têm a redação nem os hooks dele.
//!
//! O bloco só vai quando muda, como no turno de provider (J48), e entra no transcript do turno,
//! para uma sessão nova do agente recebê-lo no handoff.

use std::fmt::Write as _;
use std::io::Write as _;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use trama_core::Turn;
use trama_environments::Target;

use super::turn::{EnvironmentAccess, send_block};
use super::{SERVER_NAME, STATE_DIR, TurnEnvironments};
use crate::RuntimeError;
use crate::runtime::Inner;

/// O que o prompt do turno ACP leva sobre os ambientes, com o `ssh_config` do turno, que é
/// apagado quando este valor sai de cena.
#[derive(Debug, Default)]
pub struct AcpEnvironments {
    /// O texto que vai depois do prompt da pessoa; `None` num turno sem ambiente remoto.
    pub text: Option<String>,
    /// Guardado só para o arquivo viver enquanto o turno roda.
    _config: Option<TurnSshConfig>,
}

/// O texto do prompt do turno ACP sobre os ambientes citados: pelo `trama-env`, quando a sessão o
/// tem (`server`), ou pelo `ssh_config` do turno. Grava o bloco do turno quando ele muda.
pub async fn prompt(
    inner: &Inner,
    turn: &Turn,
    environments: &TurnEnvironments,
    server: bool,
) -> Result<AcpEnvironments, RuntimeError> {
    if environments.remotes().next().is_none() {
        // O bloco só do `@localmachine` volta quando o turno anterior citou um remoto (J48).
        let reach = if server {
            EnvironmentAccess::Server
        } else {
            EnvironmentAccess::Shell
        };
        let block = environments.block_by(reach);
        let sent = send_block(inner, turn, environments, block.clone()).await?;
        return Ok(AcpEnvironments {
            text: sent.then_some(block),
            _config: None,
        });
    }
    let cited = environments.cited_remotes();
    let (reach, mut text, config) = if server {
        let text = format!(
            "This turn cites {cited}. To read, edit, search or run commands there, use the tools \
             of the `{SERVER_NAME}` MCP server, with `environment` set to the environment, like \
             `@{}`. Your own tools reach only `@localmachine`.",
            environments.principal()
        );
        (EnvironmentAccess::Server, text, None)
    } else {
        let config = TurnSshConfig::write(inner, turn, environments)?;
        let mut text = format!(
            "This turn cites {cited}. This session has no `{SERVER_NAME}` MCP server, so reach \
             them through the shell, with these commands:\n"
        );
        for line in shell_lines(environments, config.as_ref().map(|config| &*config.path)) {
            let _ = writeln!(text, "- {line}");
        }
        text.push_str(
            "Replace `<command>` with the command. These commands work only during this turn.",
        );
        (EnvironmentAccess::Shell, text, config)
    };
    let block = environments.block_by(reach);
    if send_block(inner, turn, environments, block.clone()).await? {
        text = format!("{text}\n\n{block}");
    }
    Ok(AcpEnvironments {
        text: Some(text),
        _config: config,
    })
}

/// Como o agente alcança cada remoto citado e conectado pelo shell. Um remoto que não conectou
/// fica de fora, e o bloco do turno diz só o nome dele.
fn shell_lines(environments: &TurnEnvironments, config: Option<&Path>) -> Vec<String> {
    environments
        .connected()
        .into_iter()
        .filter_map(|(name, connection)| {
            let root = connection.params().root.display().to_string();
            let command = quote(&format!("cd {} && <command>", quote(&root)));
            Some(match connection.transport().target() {
                Target::Ssh { .. } => format!(
                    "`@{name}`: `ssh -F {} trama-{name} {command}`",
                    quote(&config?.display().to_string())
                ),
                Target::Docker {
                    command: docker,
                    container,
                } => format!(
                    "`@{name}`: `{} exec -i {} sh -c {command}`",
                    quote(docker),
                    quote(container)
                ),
                Target::Devcontainer { folder } => format!(
                    "`@{name}`: `devcontainer exec --workspace-folder {} sh -c {command}`",
                    quote(folder)
                ),
            })
        })
        .collect()
}

/// O texto entre aspas simples do shell, quando ele tem algo além de letras, dígitos e `/._-`.
fn quote(text: &str) -> String {
    let plain = !text.is_empty()
        && text
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || "/._-@:".contains(character));
    if plain {
        text.to_owned()
    } else {
        format!("'{}'", text.replace('\'', r"'\''"))
    }
}

/// O `ssh_config` de um turno, na pasta dos ambientes da instância, apagado quando sai de cena.
#[derive(Debug)]
struct TurnSshConfig {
    path: PathBuf,
}

impl TurnSshConfig {
    /// Grava o arquivo com um bloco por ambiente SSH conectado; `None` sem nenhum.
    fn write(
        inner: &Inner,
        turn: &Turn,
        environments: &TurnEnvironments,
    ) -> Result<Option<Self>, RuntimeError> {
        let mut text = format!(
            "# O ssh_config do turno {} do Trama, apagado quando o turno acaba. As chamadas por \
             ele passam pela conexão mestra aberta e não têm a redação nem os hooks do Trama.\n",
            turn.id
        );
        let mut hosts = 0;
        for (name, connection) in environments.connected() {
            if let Some(host) = connection
                .transport()
                .ssh_config_host(&format!("trama-{name}"))
            {
                let _ = write!(text, "\n{host}");
                hosts += 1;
            }
        }
        if hosts == 0 {
            return Ok(None);
        }
        let dir = inner.instance.dir().join(STATE_DIR);
        let failed = |error: std::io::Error| {
            RuntimeError::Environments(format!(
                "não foi possível gravar o ssh_config do turno em {}: {error}",
                dir.display()
            ))
        };
        std::fs::create_dir_all(&dir).map_err(failed)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(failed)?;
        let path = dir.join(format!("turn-{}.conf", turn.id));
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .map_err(failed)?;
        let config = Self { path };
        file.write_all(text.as_bytes()).map_err(failed)?;
        Ok(Some(config))
    }
}

impl Drop for TurnSshConfig {
    fn drop(&mut self) {
        if let Err(error) = std::fs::remove_file(&self.path)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(%error, "the turn ssh_config could not be removed");
        }
    }
}
