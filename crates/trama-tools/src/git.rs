//! O remote, o HEAD e a branch de um repositório git, lidos sem fetch e sem gravar o índice: a
//! conferência de um ambiente lê o checkout local e o remoto pelo mesmo caminho.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;

use tokio::process::Command;

/// O remote, o HEAD e a branch de um repositório.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Repository {
    /// A URL do `origin`, ou do primeiro remote quando não há `origin`.
    pub remote_url: Option<String>,
    /// O commit do HEAD; `None` num repositório sem commit.
    pub head: Option<String>,
    /// A branch do HEAD; `None` num HEAD destacado.
    pub branch: Option<String>,
}

/// O remote, o HEAD e a branch do repositório na pasta, com o git rodando só com as variáveis de
/// `env`.
pub async fn repository(dir: &Path, env: &[(OsString, OsString)]) -> Repository {
    let head = git(dir, env, &["rev-parse", "--verify", "-q", "HEAD"]).await;
    let branch = git(dir, env, &["symbolic-ref", "-q", "--short", "HEAD"]).await;
    let mut remote_url = git(dir, env, &["remote", "get-url", "origin"]).await;
    if remote_url.is_none()
        && let Some(remotes) = git(dir, env, &["remote"]).await
        && let Some(first) = remotes.lines().next()
    {
        remote_url = git(dir, env, &["remote", "get-url", first]).await;
    }
    Repository {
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
