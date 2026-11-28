//! O git dos checkouts isolados (ADR 0008): o worktree da thread, o merge de volta e o que a
//! pessoa precisa saber deles.
//!
//! O git roda pelo executor do crate, [`crate::git`], com a pasta home do runtime, de onde saem a
//! identidade e a config da pessoa.

use std::ffi::OsString;
use std::hash::{Hash, Hasher};
use std::io::Read as _;
use std::path::{Path, PathBuf};

use std::os::unix::ffi::OsStrExt as _;

pub use crate::git::{environment, run, run_raw};

/// O `.gitignore` que o marcador do checkout cria em `.trama/`: uma mudança só dele não é trabalho
/// da pessoa.
const MARKER_IGNORE: &str = ".trama/.gitignore";

/// Os caminhos com mudança não commitada no repositório em `dir`, inclusive os novos, fora o
/// `.gitignore` do marcador do checkout.
pub fn uncommitted(env: &[(OsString, OsString)], dir: &Path) -> Result<Vec<String>, String> {
    Ok(changes(env, dir)?
        .iter()
        .map(|entry| entry.path.to_string_lossy().into_owned())
        .collect())
}

#[derive(Hash)]
struct Change {
    status: [u8; 2],
    path: PathBuf,
    previous: Option<PathBuf>,
}

fn changes(env: &[(OsString, OsString)], dir: &Path) -> Result<Vec<Change>, String> {
    let ran = run_raw(
        env,
        dir,
        &["status", "--porcelain=v1", "-z", "--untracked-files=all"],
        None,
    );
    if !ran.success {
        return Err(ran.stderr.trim().to_owned());
    }
    let mut changes = Vec::new();
    let mut entries = ran
        .stdout
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty());
    while let Some(entry) = entries.next() {
        let [x, y, b' ', path @ ..] = entry else {
            return Err("Git returned an invalid status entry".to_owned());
        };
        let status = [*x, *y];
        let path = PathBuf::from(std::ffi::OsStr::from_bytes(path));
        let previous = status
            .iter()
            .any(|byte| matches!(byte, b'R' | b'C'))
            .then(|| {
                entries
                    .next()
                    .map(std::ffi::OsStr::from_bytes)
                    .map(PathBuf::from)
            })
            .flatten();
        if path != Path::new(MARKER_IGNORE) {
            changes.push(Change {
                status,
                path,
                previous,
            });
        }
    }
    Ok(changes)
}

/// Includes both the staged blobs and the bytes that would be lost from the worktree.
pub fn seal_uncommitted(
    env: &[(OsString, OsString)],
    dir: &Path,
    seal: &mut impl Hasher,
) -> Result<usize, String> {
    let changes = changes(env, dir)?;
    if !changes.is_empty() {
        let exclude = format!(":(exclude){MARKER_IGNORE}");
        let index = run_raw(
            env,
            dir,
            &["ls-files", "--stage", "-z", "--", ".", &exclude],
            None,
        );
        if !index.success {
            return Err(index.stderr.trim().to_owned());
        }
        index.stdout.hash(seal);
    }
    changes.hash(seal);
    for entry in &changes {
        let path = dir.join(&entry.path);
        seal_entry(&path, seal).map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(changes.len())
}

fn seal_entry(path: &Path, seal: &mut impl Hasher) -> std::io::Result<()> {
    use sha2::{Digest as _, Sha256};
    use std::os::unix::fs::MetadataExt as _;

    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    metadata.mode().hash(seal);
    if metadata.is_symlink() {
        std::fs::read_link(path)?.hash(seal);
    } else if metadata.is_file() {
        let mut file = std::fs::File::open(path)?;
        let mut digest = Sha256::new();
        let mut buffer = [0; 8192];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            digest.update(&buffer[..read]);
        }
        digest.finalize().hash(seal);
    }
    Ok(())
}

/// The commit of the HEAD of the repository in `dir`.
pub fn head(env: &[(OsString, OsString)], dir: &Path) -> Result<String, String> {
    let ran = run(env, dir, &["rev-parse", "--verify", "HEAD"]);
    ran.text().ok_or_else(|| ran.reason())
}

/// Brings what is not committed in the repository in `from` to the worktree in `to`, which starts
/// at the same commit (L43): the tracked files as `from` has them, the deleted ones included, and
/// the new files git does not ignore. Staged and unstaged changes both arrive unstaged, and the
/// `.gitignore` of the checkout marker stays out.
pub fn carry_uncommitted(
    env: &[(OsString, OsString)],
    from: &Path,
    to: &Path,
    base: &str,
) -> Result<(), String> {
    let exclude = format!(":(exclude){MARKER_IGNORE}");
    // The prefixes and the root are fixed, whatever the person's diff settings say.
    let diff = run_raw(
        env,
        from,
        &[
            "diff",
            "--binary",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--no-relative",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            base,
            "--",
            ".",
            &exclude,
        ],
        None,
    );
    if !diff.success {
        return Err(diff.stderr.trim().to_owned());
    }
    if !diff.stdout.is_empty() {
        let applied = run_raw(
            env,
            to,
            &["apply", "--binary", "--whitespace=nowarn", "-"],
            Some(&diff.stdout),
        );
        if !applied.success {
            return Err(applied.stderr.trim().to_owned());
        }
    }
    let listed = run_raw(
        env,
        from,
        &["ls-files", "--others", "--exclude-standard", "-z"],
        None,
    );
    if !listed.success {
        return Err(listed.stderr.trim().to_owned());
    }
    for path in listed.stdout.split(|byte| *byte == 0) {
        let relative = Path::new(std::ffi::OsStr::from_bytes(path));
        if path.is_empty() || relative == Path::new(MARKER_IGNORE) {
            continue;
        }
        copy_entry(&from.join(relative), &to.join(relative))
            .map_err(|error| format!("{}: {error}", relative.display()))?;
    }
    Ok(())
}

/// Copies the file, or recreates the symbolic link, at `to`, with the folders above it.
fn copy_entry(from: &Path, to: &Path) -> std::io::Result<()> {
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::symlink_metadata(from)?.file_type().is_symlink() {
        std::os::unix::fs::symlink(std::fs::read_link(from)?, to)
    } else {
        std::fs::copy(from, to).map(|_| ())
    }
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

/// The commit `reference` points to in the repository in `dir`: a branch name or `HEAD`.
pub fn tip(env: &[(OsString, OsString)], dir: &Path, reference: &str) -> Option<String> {
    let reference = if reference == "HEAD" {
        reference.to_owned()
    } else {
        format!("refs/heads/{reference}")
    };
    run(env, dir, &["rev-parse", "--verify", "-q", &reference]).text()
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

/// Creates the worktree in `target` on `branch`, which already exists.
pub fn attach_worktree(
    env: &[(OsString, OsString)],
    origin: &Path,
    branch: &str,
    target: &Path,
) -> Result<(), String> {
    let target = target.to_string_lossy();
    let ran = run(
        env,
        origin,
        &["worktree", "add", "--quiet", "--", &target, branch],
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
