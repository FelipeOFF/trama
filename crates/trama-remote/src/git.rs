//! O `git/status`: o remote, o HEAD e a branch de cada repositório pedido, sem fetch.

use std::ffi::OsString;
use std::path::{Component, Path};
use std::process::Stdio;

use tokio::process::Command;
use trama_remote_protocol::{Error, GitRepository, RepositoryStatus};

use crate::rpc::invalid_params;

/// Como está o repositório no caminho relativo à raiz. Um caminho fora da raiz é recusado com o
/// erro das tools.
pub async fn status(
    root: &Path,
    path: &str,
    env: &[(OsString, OsString)],
) -> Result<RepositoryStatus, Error> {
    let inside = Path::new(path)
        .components()
        .all(|component| matches!(component, Component::Normal(_) | Component::CurDir));
    if !inside {
        return Err(outside(path));
    }
    let lexical = root.join(path);
    if std::fs::symlink_metadata(&lexical).is_err() {
        return Ok(absent(path));
    }
    let resolved = trama_tools::path::resolve(root, if path.is_empty() { "." } else { path })
        .map_err(invalid_params)?;
    if !resolved.real.is_dir() {
        return Ok(absent(path));
    }
    let git = if resolved.real.join(".git").exists() {
        Some(repository(&resolved.real, env).await)
    } else {
        None
    };
    Ok(RepositoryStatus {
        path: path.to_owned(),
        exists: true,
        git,
    })
}

fn outside(path: &str) -> Error {
    invalid_params(format!(
        "`{path}` is outside the checkout; tools only reach files inside it."
    ))
}

fn absent(path: &str) -> RepositoryStatus {
    RepositoryStatus {
        path: path.to_owned(),
        exists: false,
        git: None,
    }
}

/// O remote, o HEAD e a branch do repositório na pasta.
async fn repository(dir: &Path, env: &[(OsString, OsString)]) -> GitRepository {
    let head = git(dir, env, &["rev-parse", "--verify", "-q", "HEAD"]).await;
    let branch = git(dir, env, &["symbolic-ref", "-q", "--short", "HEAD"]).await;
    let mut remote_url = git(dir, env, &["remote", "get-url", "origin"]).await;
    if remote_url.is_none()
        && let Some(remotes) = git(dir, env, &["remote"]).await
        && let Some(first) = remotes.lines().next()
    {
        remote_url = git(dir, env, &["remote", "get-url", first]).await;
    }
    GitRepository {
        remote_url,
        head,
        branch,
    }
}

/// A saída do comando git, sem o fim de linha, ou `None` quando ele falha ou não imprime nada.
async fn git(dir: &Path, env: &[(OsString, OsString)], args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        // Uma leitura não grava o índice, e nada pede senha.
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !text.is_empty()).then_some(text)
}
