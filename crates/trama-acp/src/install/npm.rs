//! A instalação pelo npm, para quando não há binário da plataforma: Node.js do sistema, 22 ou
//! mais, e cache próprio do npm (G05). O `agent` é o nome do agente nas mensagens.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use serde_json::Value;
use tokio::process::Command;

use super::{InstallError, MINIMUM_NODE_MAJOR};

/// Quanto do fim do stderr do npm vai na mensagem de erro.
const STDERR_TAIL: usize = 2000;

/// O Node.js a usar: o configurado, ou o primeiro `node` do PATH do login shell. A versão é
/// conferida.
pub async fn node(
    agent: &'static str,
    configured: Option<&Path>,
    environment: &[(OsString, OsString)],
) -> Result<PathBuf, InstallError> {
    let node = match configured {
        Some(path) => path.to_owned(),
        None => search_path("node", environment).ok_or(InstallError::NodeNotFound { agent })?,
    };
    let output = command(&node, &node, environment)
        .arg("--version")
        .output()
        .await
        .map_err(|error| InstallError::NodeNotRunnable {
            path: node.clone(),
            reason: error.to_string(),
        })?;
    let version = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if !output.status.success() {
        return Err(InstallError::NodeNotRunnable {
            path: node,
            reason: format!("`node --version` terminou com {}", output.status),
        });
    }
    let major = version
        .strip_prefix('v')
        .and_then(|version| version.split('.').next())
        .and_then(|major| major.parse::<u64>().ok())
        .ok_or_else(|| InstallError::NodeNotRunnable {
            path: node.clone(),
            reason: format!("`node --version` respondeu `{version}`"),
        })?;
    if major < MINIMUM_NODE_MAJOR {
        return Err(InstallError::NodeTooOld {
            agent,
            path: node,
            version,
        });
    }
    Ok(node)
}

/// O pacote npm de um agente: o nome do agente nas mensagens, o pacote com a versão
/// (`nome@versão`), o nome sem ela e o `bin` que sobe o agente, se a política diz um.
pub struct Package<'a> {
    pub agent: &'static str,
    pub spec: &'a str,
    pub name: &'a str,
    pub bin: Option<&'a str>,
}

/// Instala o pacote em `dir` com o npm ao lado de `node`, ou o do PATH, e o cache em `cache`.
/// Devolve o script que `node` roda para subir o agente.
pub async fn install(
    node: &Path,
    package: &Package<'_>,
    dir: &Path,
    cache: &Path,
    environment: &[(OsString, OsString)],
) -> Result<PathBuf, InstallError> {
    let agent = package.agent;
    let npm = node
        .parent()
        .map(|bin| bin.join("npm"))
        .filter(|npm| npm.is_file())
        .or_else(|| search_path("npm", environment))
        .ok_or_else(|| InstallError::NpmNotFound {
            node: node.to_owned(),
        })?;
    let output = command(&npm, node, environment)
        .arg("install")
        .arg("--prefix")
        .arg(dir)
        .arg("--cache")
        .arg(cache)
        .args(["--no-audit", "--no-fund", "--no-update-notifier"])
        .arg(package.spec)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|error| InstallError::Npm {
            agent,
            termination: format!("não rodou `{}`", npm.display()),
            stderr: error.to_string(),
        })?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let start = stderr.len().saturating_sub(STDERR_TAIL);
        let start = (start..stderr.len())
            .find(|&at| stderr.is_char_boundary(at))
            .unwrap_or(stderr.len());
        return Err(InstallError::Npm {
            agent,
            termination: output.status.to_string(),
            stderr: stderr[start..].trim().to_owned(),
        });
    }
    executable(
        agent,
        &dir.join("node_modules").join(package.name),
        package.bin,
    )
}

/// O executável que o `package.json` do pacote declara em `bin`: o `wanted`, se ele o declara,
/// senão o primeiro.
fn executable(
    agent: &'static str,
    package: &Path,
    wanted: Option<&str>,
) -> Result<PathBuf, InstallError> {
    let manifest = package.join("package.json");
    let failed = |reason: String| InstallError::NpmPackage { agent, reason };
    let bytes = std::fs::read(&manifest)
        .map_err(|error| failed(format!("{}: {error}", manifest.display())))?;
    let manifest: Value =
        serde_json::from_slice(&bytes).map_err(|error| failed(error.to_string()))?;
    let bin = match &manifest["bin"] {
        Value::String(bin) => Some(bin.as_str()),
        Value::Object(bins) => wanted
            .and_then(|wanted| bins.get(wanted))
            .or_else(|| bins.values().next())
            .and_then(Value::as_str),
        _ => None,
    }
    .ok_or_else(|| failed("o `package.json` não tem `bin`".to_owned()))?;
    Ok(package.join(bin))
}

/// Um comando com o ambiente limpo e refeito do login shell, com o diretório de `node` à frente
/// no PATH, para os scripts com `#!/usr/bin/env node` acharem o mesmo Node.js.
fn command(program: &Path, node: &Path, environment: &[(OsString, OsString)]) -> Command {
    let mut command = Command::new(program);
    command.env_clear();
    command.envs(environment.iter().map(|(key, value)| (key, value)));
    let path = environment
        .iter()
        .find(|(key, _)| key == "PATH")
        .map(|(_, value)| value.clone());
    let dirs = node
        .parent()
        .map(Path::to_owned)
        .into_iter()
        .chain(path.iter().flat_map(std::env::split_paths));
    if let Ok(path) = std::env::join_paths(dirs) {
        command.env("PATH", path);
    }
    command
}

/// O primeiro `name` nos diretórios do PATH de `environment`.
fn search_path(name: &str, environment: &[(OsString, OsString)]) -> Option<PathBuf> {
    let path = environment
        .iter()
        .find(|(key, _)| key == OsStr::new("PATH"))?;
    std::env::split_paths(&path.1)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}
