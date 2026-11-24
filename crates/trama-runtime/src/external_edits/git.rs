//! O HEAD do git de uma pasta, lido dos arquivos do `.git` a cada rodada, sem rodar o git, e os
//! caminhos que o git mudou entre dois commits, quando o HEAD se moveu (K25).

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use trama_db::GitHead;

/// O HEAD da pasta, quando ela é a raiz de um repositório git: a branch e o commit, se houver.
pub fn head(root: &Path) -> Option<GitHead> {
    let git_dir = git_dir(root)?;
    let common = fs::read_to_string(git_dir.join("commondir"))
        .map_or_else(|_| git_dir.clone(), |dir| git_dir.join(dir.trim()));
    let head = fs::read_to_string(git_dir.join("HEAD")).ok()?;
    let head = head.trim();
    Some(match head.strip_prefix("ref: ") {
        Some(reference) => GitHead {
            branch: Some(
                reference
                    .strip_prefix("refs/heads/")
                    .unwrap_or(reference)
                    .to_owned(),
            ),
            commit: resolved(&git_dir, &common, reference),
        },
        None => GitHead {
            branch: None,
            commit: Some(head.to_owned()),
        },
    })
}

/// A pasta `.git` da raiz: a própria pasta ou a que o arquivo `.git` de um worktree aponta.
fn git_dir(root: &Path) -> Option<PathBuf> {
    let dot_git = root.join(".git");
    let metadata = fs::symlink_metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return Some(dot_git);
    }
    let pointer = fs::read_to_string(&dot_git).ok()?;
    let target = pointer.trim().strip_prefix("gitdir:")?.trim();
    Some(root.join(target))
}

/// O commit de uma ref: o arquivo solto dela ou a linha dela no `packed-refs`.
fn resolved(git_dir: &Path, common: &Path, reference: &str) -> Option<String> {
    for dir in [git_dir, common] {
        if let Ok(commit) = fs::read_to_string(dir.join(reference)) {
            return Some(commit.trim().to_owned());
        }
    }
    let packed = fs::read_to_string(common.join("packed-refs")).ok()?;
    packed.lines().find_map(|line| {
        let (commit, name) = line.split_once(' ')?;
        (name == reference).then(|| commit.to_owned())
    })
}

/// Os caminhos que o git mudou entre os dois commits, relativos à raiz do repositório; `None`
/// quando o git não consegue comparar os dois, como num commit que não existe mais. Roda pelo
/// executor do crate, com o ambiente `env`.
pub fn changed_paths(
    env: &[(OsString, OsString)],
    root: &Path,
    from: &str,
    to: &str,
) -> Option<HashSet<String>> {
    let ran = crate::git::run(
        env,
        root,
        &["diff", "--name-only", "--no-renames", "-z", from, to, "--"],
    );
    ran.success.then(|| {
        ran.stdout
            .split('\0')
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    })
}
