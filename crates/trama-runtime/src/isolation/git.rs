//! O git dos checkouts isolados (ADR 0008): o worktree da thread, o merge de volta e o que a
//! pessoa precisa saber deles.
//!
//! O git roda com o ambiente do processo, sem as credenciais dos providers nem as variáveis
//! `GIT_*` que um hook do git em volta do Trama deixaria, e com a pasta home do runtime, de onde
//! saem a identidade e a config da pessoa. Nada pede senha.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use trama_llm::credentials::credential_env_vars;

/// O `.gitignore` que o marcador do checkout cria em `.trama/`: uma mudança só dele não é trabalho
/// da pessoa.
const MARKER_IGNORE: &str = ".trama/.gitignore";

/// O que um comando do git devolveu.
#[derive(Debug, Clone)]
pub struct Ran {
    pub success: bool,
    pub stdout: String,
    pub stderr: String,
}

impl Ran {
    /// O stdout sem o fim de linha, quando o comando deu certo.
    pub fn text(&self) -> Option<String> {
        self.success.then(|| self.stdout.trim().to_owned())
    }

    /// Por que o comando falhou, para a pessoa.
    pub fn reason(&self) -> String {
        let stderr = self.stderr.trim();
        if stderr.is_empty() {
            self.stdout.trim().to_owned()
        } else {
            stderr.to_owned()
        }
    }
}

/// O ambiente do git: o do processo, sem credenciais nem `GIT_*`, com a pasta home do runtime.
pub fn environment(home: Option<&Path>) -> Vec<(OsString, OsString)> {
    let mut env: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(name, _)| {
            let text = name.to_string_lossy();
            !text.starts_with("GIT_") && !credential_env_vars().any(|var| text == var)
        })
        .filter(|(name, _)| home.is_none() || (name != "HOME" && name != "XDG_CONFIG_HOME"))
        .collect();
    if let Some(home) = home {
        env.push(("HOME".into(), home.as_os_str().to_owned()));
    }
    env.push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
    env
}

/// Roda o git em `dir`. Um git que nem sobe vira uma falha com o motivo.
pub fn run(env: &[(OsString, OsString)], dir: &Path, args: &[&str]) -> Ran {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(name, value)| (name, value)))
        .stdin(Stdio::null())
        .output();
    match output {
        Ok(output) => Ran {
            success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        },
        Err(error) => Ran {
            success: false,
            stdout: String::new(),
            stderr: format!("o git não rodou: {error}"),
        },
    }
}

/// Os caminhos com mudança não commitada no repositório em `dir`, inclusive os novos, fora o
/// `.gitignore` do marcador do checkout.
pub fn uncommitted(env: &[(OsString, OsString)], dir: &Path) -> Result<Vec<String>, String> {
    let ran = run(
        env,
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
    );
    if !ran.success {
        return Err(ran.reason());
    }
    let mut paths = Vec::new();
    let mut entries = ran.stdout.split('\0').filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let (status, path) = entry.split_at(entry.len().min(3));
        // Um rename traz o caminho de antes logo depois.
        if status.starts_with('R') || status.starts_with('C') {
            entries.next();
        }
        if path != MARKER_IGNORE {
            paths.push(path.to_owned());
        }
    }
    Ok(paths)
}

/// A branch do HEAD do repositório em `dir`; `None` num HEAD destacado.
pub fn current_branch(env: &[(OsString, OsString)], dir: &Path) -> Option<String> {
    run(env, dir, &["symbolic-ref", "-q", "--short", "HEAD"])
        .text()
        .filter(|branch| !branch.is_empty())
}

/// Se a branch existe no repositório em `dir`.
pub fn branch_exists(env: &[(OsString, OsString)], dir: &Path, branch: &str) -> bool {
    run(
        env,
        dir,
        &[
            "rev-parse",
            "--verify",
            "-q",
            &format!("refs/heads/{branch}"),
        ],
    )
    .success
}

/// Quantos commits a branch tem que `into` não tem.
pub fn ahead(env: &[(OsString, OsString)], dir: &Path, branch: &str, into: &str) -> usize {
    run(
        env,
        dir,
        &["rev-list", "--count", &format!("{into}..{branch}"), "--"],
    )
    .text()
    .and_then(|count| count.parse().ok())
    .unwrap_or(0)
}

/// Cria o worktree em `target`, numa branch nova `branch` a partir de `start`.
pub fn add_worktree(
    env: &[(OsString, OsString)],
    origin: &Path,
    branch: &str,
    target: &Path,
    start: &str,
) -> Result<(), String> {
    let target = target.to_string_lossy();
    let ran = run(
        env,
        origin,
        &[
            "worktree", "add", "--quiet", "-b", branch, "--", &target, start,
        ],
    );
    if ran.success {
        Ok(())
    } else {
        Err(ran.reason())
    }
}

/// Tira o worktree em `target` do repositório, apagando a pasta.
pub fn remove_worktree(
    env: &[(OsString, OsString)],
    origin: &Path,
    target: &Path,
) -> Result<(), String> {
    let target = target.to_string_lossy();
    let ran = run(
        env,
        origin,
        &["worktree", "remove", "--force", "--", &target],
    );
    if ran.success || !Path::new(target.as_ref()).exists() {
        // O registro de um worktree cuja pasta sumiu sai no prune.
        run(env, origin, &["worktree", "prune"]);
        Ok(())
    } else {
        Err(ran.reason())
    }
}

/// Apaga a branch: só se o trabalho dela já está mesclado, ou de qualquer jeito com `force`.
pub fn delete_branch(env: &[(OsString, OsString)], origin: &Path, branch: &str, force: bool) {
    let flag = if force { "-D" } else { "-d" };
    run(env, origin, &["branch", "--quiet", flag, "--", branch]);
}

/// Commita na branch do worktree tudo o que ainda não foi commitado, para a pasta poder sair sem
/// perder o trabalho.
pub fn commit_all(env: &[(OsString, OsString)], dir: &Path, message: &str) -> Result<(), String> {
    let exclude = format!(":(exclude){MARKER_IGNORE}");
    let added = run(env, dir, &["add", "--all", "--", ".", &exclude]);
    if !added.success {
        return Err(added.reason());
    }
    let ran = run(env, dir, &["commit", "--quiet", "-m", message]);
    if ran.success {
        Ok(())
    } else {
        Err(ran.reason())
    }
}

/// Como terminou um `git merge --no-ff`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Merging {
    /// O merge entrou, com um commit de merge.
    Merged,
    /// A branch não tinha nada que a origem não tivesse.
    UpToDate,
    /// O merge parou nos conflitos, como o git deixa: com os marcadores e o merge em andamento.
    Conflict { files: Vec<PathBuf> },
    /// O git recusou o merge.
    Failed { reason: String },
}

/// Mescla a branch na branch atual do repositório em `origin`.
pub fn merge(env: &[(OsString, OsString)], origin: &Path, branch: &str) -> Merging {
    let into = current_branch(env, origin).unwrap_or_else(|| "HEAD".to_owned());
    if ahead(env, origin, branch, &into) == 0 {
        return Merging::UpToDate;
    }
    let message = format!("Merge da branch {branch} do checkout isolado");
    let ran = run(
        env,
        origin,
        &["merge", "--no-ff", "--no-edit", "-m", &message, branch],
    );
    if ran.success {
        return Merging::Merged;
    }
    let conflicts = run(
        env,
        origin,
        &["diff", "--name-only", "--diff-filter=U", "-z"],
    );
    let files: Vec<PathBuf> = conflicts
        .stdout
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .collect();
    if files.is_empty() {
        Merging::Failed {
            reason: ran.reason(),
        }
    } else {
        Merging::Conflict { files }
    }
}
