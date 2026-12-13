//! "Clone Git Project" (#216): adds a project from a Git remote into storage the Trama manages,
//! as the reference's `CloneProject` ("Adds a project from a Git remote into Delta-managed
//! storage."), which finds the projects that exist, then clones or fetches.
//!
//! The clone goes to `workspace.clone_dir`, `<instance>/projects` unless it says another folder,
//! under the repository's name. A folder there that already holds a clone of the same remote is
//! fetched instead of cloned again; one that holds something else makes the new clone take the
//! next free name (`name-2`).
//!
//! The runtime never asks for or keeps a credential. The git runs with the environment of
//! [`crate::git::environment`], which never prompts, and an ssh that fails instead of asking, so
//! a remote that needs a password the machine's own git setup does not supply fails with git's
//! message.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use crate::git;
use crate::settings::Settings;
use crate::{Runtime, RuntimeError};

/// The setting of the folder the cloned projects go to.
pub const CLONE_DIR_SETTING: &str = "workspace.clone_dir";
/// The folder of the instance the clones go to when the setting is empty.
const DEFAULT_DIR: &str = "projects";
/// The transports a clone may use: no `ext::` command, which runs a program of the address.
const ALLOWED_PROTOCOLS: &str = "file:git:http:https:ssh";
/// An ssh that never asks for a password or a passphrase.
const SSH_COMMAND: &str = "ssh -o BatchMode=yes";

/// Where a clone goes, and whether it is a fetch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CloneTarget {
    /// The address of the remote, as given.
    pub url: String,
    /// The folder of the project.
    pub destination: PathBuf,
    /// Whether the folder already holds a clone of the remote, which only needs a fetch.
    pub existing: bool,
}

/// The name of the repository an address points to, as the folder of its clone: the last part of
/// the address without `.git`, with anything but letters, digits, `.`, `_` and `-` as `-`.
pub fn repository_name(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/');
    let url = url.strip_suffix(".git").unwrap_or(url);
    let last = url.rsplit(['/', ':', '\\']).next()?;
    let name: String = last
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let name = name.trim_start_matches(['.', '-']).to_owned();
    (!name.is_empty()).then_some(name)
}

/// The address once checked: git would read an address that starts with `-` as an option.
fn checked_url(url: &str) -> Result<String, RuntimeError> {
    let url = url.trim();
    if url.is_empty() {
        return Err(not_cloned("Enter the address of a Git repository."));
    }
    if url.starts_with('-') || url.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(not_cloned("This is not the address of a Git repository."));
    }
    Ok(url.to_owned())
}

fn not_cloned(reason: impl Into<String>) -> RuntimeError {
    RuntimeError::ProjectNotCloned {
        reason: reason.into(),
    }
}

/// The two addresses of the same remote: the same text without a final `/` or `.git`.
fn same_remote(a: &str, b: &str) -> bool {
    let plain = |url: &str| {
        let url = url.trim().trim_end_matches('/');
        url.strip_suffix(".git").unwrap_or(url).to_owned()
    };
    plain(a) == plain(b)
}

/// The first folder of `dir` for the repository: its name when it is free or holds a clone of the
/// remote, else the name with the first free number.
fn destination(
    env: &[(std::ffi::OsString, std::ffi::OsString)],
    dir: &Path,
    name: &str,
    url: &str,
) -> (PathBuf, bool) {
    for number in 1u32.. {
        let candidate = if number == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{name}-{number}"))
        };
        if !candidate.exists() {
            return (candidate, false);
        }
        let origin = git::run(env, &candidate, &["remote", "get-url", "origin"]).text();
        if origin.is_some_and(|origin| same_remote(&origin, url)) {
            return (candidate, true);
        }
    }
    unreachable!("a free number always comes")
}

impl Runtime {
    /// The folder the cloned projects go to: `workspace.clone_dir` of the instance's settings
    /// (`~/` is the home folder), or `projects` in the instance's folder.
    pub fn clone_dir(&self) -> Result<PathBuf, RuntimeError> {
        let settings: Settings = self.inner.settings(None)?;
        let configured: Option<String> = settings.get(CLONE_DIR_SETTING)?;
        Ok(match configured.filter(|dir| !dir.trim().is_empty()) {
            Some(dir) => match (dir.strip_prefix("~/"), self.inner.home.as_deref()) {
                (Some(rest), Some(home)) => home.join(rest),
                _ => PathBuf::from(dir),
            },
            None => self.inner.instance.dir().join(DEFAULT_DIR),
        })
    }

    /// "Finding existing projects": where the clone of the address goes, and whether that folder
    /// already holds the project.
    pub async fn find_clone_target(&self, url: &str) -> Result<CloneTarget, RuntimeError> {
        let url = checked_url(url)?;
        let name = repository_name(&url)
            .ok_or_else(|| not_cloned("This is not the address of a Git repository."))?;
        let base = self.clone_dir()?;
        let env = git::environment(self.inner.home.as_deref());
        let found = tokio::task::spawn_blocking({
            let url = url.clone();
            move || destination(&env, &base, &name, &url)
        })
        .await
        .map_err(|_| RuntimeError::Stopped)?;
        Ok(CloneTarget {
            url,
            destination: found.0,
            existing: found.1,
        })
    }

    /// "Cloning project" or "Fetching project": makes the folder of the target, or brings the one
    /// it has up to date, and returns it. The git dies with the future, and a clone it did not
    /// finish leaves no folder behind.
    pub async fn clone_project(&self, target: &CloneTarget) -> Result<PathBuf, RuntimeError> {
        let mut env = git::environment(self.inner.home.as_deref());
        env.push(("GIT_ALLOW_PROTOCOL".into(), ALLOWED_PROTOCOLS.into()));
        env.push(("GIT_SSH_COMMAND".into(), SSH_COMMAND.into()));
        let mut command = tokio::process::Command::new("git");
        if target.existing {
            command
                .arg("-C")
                .arg(&target.destination)
                .args(["fetch", "--prune", "origin"]);
        } else {
            if let Some(parent) = target.destination.parent() {
                std::fs::create_dir_all(parent).map_err(|error| {
                    not_cloned(format!("{} could not be made: {error}", parent.display()))
                })?;
            }
            command
                .args(["clone", "--"])
                .arg(&target.url)
                .arg(&target.destination);
        }
        let mut guard = (!target.existing && !target.destination.exists())
            .then(|| Partial(target.destination.clone()));
        let output = command
            .env_clear()
            .envs(env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output()
            .await
            .map_err(|error| not_cloned(format!("git did not run: {error}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = stderr.trim();
            return Err(not_cloned(if reason.is_empty() {
                "git stopped without saying why.".to_owned()
            } else {
                reason.to_owned()
            }));
        }
        if let Some(mut guard) = guard.take() {
            guard.keep();
        }
        Ok(target.destination.clone())
    }
}

/// The folder of a clone under way: it goes away unless the clone finishes.
struct Partial(PathBuf);

impl Partial {
    fn keep(&mut self) {
        self.0 = PathBuf::new();
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.0.as_os_str().is_empty() {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
#[path = "clone_project_tests.rs"]
mod tests;
