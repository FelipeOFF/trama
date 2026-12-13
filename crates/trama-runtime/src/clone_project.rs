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

use std::ffi::OsString;
use std::fs::{self, File};
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use rustix::process::{Pid, Signal, kill_process_group};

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
    if url.starts_with('-')
        || url.starts_with("ext::")
        || url.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(not_cloned("This is not the address of a Git repository."));
    }
    Ok(url.to_owned())
}

fn not_cloned(reason: impl Into<String>) -> RuntimeError {
    RuntimeError::ProjectNotCloned {
        reason: reason.into(),
    }
}

fn same_remote(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir())
}

fn matches_origin(env: &[(OsString, OsString)], folder: &Path, url: &str) -> bool {
    plain_directory(folder)
        && plain_directory(&folder.join(".git"))
        && git::run(
            env,
            folder,
            &["--git-dir=.git", "remote", "get-url", "origin"],
        )
        .text()
        .is_some_and(|origin| same_remote(&origin, url))
}

fn candidate_number(folder: &str, name: &str) -> Option<u32> {
    if folder.eq_ignore_ascii_case(name) {
        return Some(1);
    }
    let (stem, suffix) = folder.rsplit_once('-')?;
    let number = suffix.parse::<u32>().ok()?;
    (stem.eq_ignore_ascii_case(name) && number >= 2 && suffix == number.to_string())
        .then_some(number)
}

/// Look for an existing clone across all suffixes before choosing the first free name.
fn existing_clone(
    env: &[(OsString, OsString)],
    dir: &Path,
    name: &str,
    url: &str,
) -> io::Result<Option<PathBuf>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut candidates = Vec::new();
    for entry in entries {
        let entry = entry?;
        if let Some(number) = candidate_number(&entry.file_name().to_string_lossy(), name) {
            candidates.push((number, entry.path()));
        }
    }
    candidates.sort_unstable();
    Ok(candidates
        .into_iter()
        .map(|(_, path)| path)
        .find(|path| matches_origin(env, path, url)))
}

fn destination(
    env: &[(OsString, OsString)],
    dir: &Path,
    name: &str,
    url: &str,
) -> io::Result<(PathBuf, bool)> {
    if let Some(existing) = existing_clone(env, dir, name, url)? {
        return Ok((existing, true));
    }
    for number in 1u32.. {
        let candidate = if number == 1 {
            dir.join(name)
        } else {
            dir.join(format!("{name}-{number}"))
        };
        match fs::symlink_metadata(&candidate) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok((candidate, false)),
            Err(error) => return Err(error),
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
        .map_err(|_| RuntimeError::Stopped)?
        .map_err(|error| not_cloned(format!("Could not inspect the clone directory: {error}")))?;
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
        let url = checked_url(&target.url)?;
        let base = self.clone_dir()?;
        let candidate = target
            .destination
            .file_name()
            .and_then(|name| name.to_str());
        if target.destination.parent() != Some(&base)
            || candidate
                .zip(repository_name(&url))
                .and_then(|(candidate, name)| candidate_number(candidate, &name))
                .is_none()
        {
            return Err(not_cloned("The project is outside the clone directory."));
        }
        let mut env = git::environment(self.inner.home.as_deref());
        env.push(("GIT_ALLOW_PROTOCOL".into(), ALLOWED_PROTOCOLS.into()));
        env.push(("GIT_SSH_COMMAND".into(), SSH_COMMAND.into()));
        let mut command = tokio::process::Command::new("git");
        let mut partial = if target.existing {
            let matches = tokio::task::spawn_blocking({
                let (env, folder, url) = (env.clone(), target.destination.clone(), url.clone());
                move || matches_origin(&env, &folder, &url)
            })
            .await
            .map_err(|_| RuntimeError::Stopped)?;
            if !matches {
                return Err(not_cloned(
                    "The project's origin no longer matches this address.",
                ));
            }
            command.current_dir(&target.destination).args([
                "--git-dir=.git",
                "--work-tree=.",
                "fetch",
                "--prune",
                "origin",
            ]);
            None
        } else {
            let source = clone_source(&url)
                .map_err(|error| not_cloned(format!("Could not resolve the address: {error}")))?;
            let reserved = Partial::reserve(&base, &target.destination).map_err(|error| {
                not_cloned(format!(
                    "Could not reserve {}: {error}",
                    target.destination.display()
                ))
            })?;
            command
                .current_dir(&target.destination)
                .args(["clone", "--"])
                .arg(source)
                .arg(".");
            Some(reserved)
        };
        let child = command
            .env_clear()
            .envs(env.iter().map(|(name, value)| (name, value)))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .process_group(0)
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| not_cloned(format!("git did not run: {error}")))?;
        let mut group = ProcessGroup(
            child
                .id()
                .and_then(|id| Pid::from_raw(i32::try_from(id).ok()?)),
        );
        let output = child
            .wait_with_output()
            .await
            .map_err(|error| not_cloned(format!("git did not run: {error}")))?;
        group.0 = None;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            let reason = stderr.trim();
            return Err(not_cloned(if reason.is_empty() {
                "git stopped without saying why.".to_owned()
            } else {
                reason.to_owned()
            }));
        }
        if let Some(partial) = &mut partial {
            partial.keep = true;
        }
        Ok(target.destination.clone())
    }
}

/// Relative local addresses are resolved before git changes to the reserved destination.
fn clone_source(url: &str) -> io::Result<OsString> {
    if url.split('/').next().is_some_and(|part| part.contains(':')) {
        return Ok(url.into());
    }
    Ok(std::path::absolute(url)?.into_os_string())
}

struct ProcessGroup(Option<Pid>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        if let Some(group) = self.0 {
            let _ = kill_process_group(group, Signal::KILL);
        }
    }
}

struct Partial {
    path: PathBuf,
    directory: File,
    keep: bool,
}

impl Partial {
    fn reserve(base: &Path, path: &Path) -> io::Result<Self> {
        fs::create_dir_all(base)?;
        fs::create_dir(path)?;
        Ok(Self {
            path: path.to_owned(),
            directory: File::open(path)?,
            keep: false,
        })
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.keep
            && let (Ok(owned), Ok(current)) =
                (self.directory.metadata(), fs::symlink_metadata(&self.path))
            && current.is_dir()
            && owned.dev() == current.dev()
            && owned.ino() == current.ino()
        {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
#[path = "clone_project_tests.rs"]
mod tests;
