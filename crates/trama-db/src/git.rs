//! Detecção de repositório git num diretório, sem chamar o binário do git.

use std::fs;
use std::path::{Path, PathBuf};

/// O git common dir de `dir` quando ele é um repositório, ou `None`.
///
/// Como no app de referência, `dir` é repositório só com `.git` direto nele: a detecção não sobe
/// pelos ancestrais, e um repositório bare, sem `.git`, não conta. Um diretório `.git` é o próprio
/// common dir. Um arquivo `.git` (worktree ligado ou submódulo) aponta com `gitdir:` para o git
/// dir, e o `commondir` dentro dele aponta para o common dir compartilhado.
pub(crate) fn common_dir(dir: &Path) -> Option<PathBuf> {
    let git_dir = git_dir(dir)?;
    match fs::read_to_string(git_dir.join("commondir")) {
        Ok(common) => fs::canonicalize(git_dir.join(common.trim())).ok(),
        Err(_) => Some(git_dir),
    }
}

/// O git dir de `dir` quando ele tem `.git` direto nele: a própria pasta `.git`, ou o diretório
/// que um arquivo `.git` aponta com `gitdir:`.
pub(crate) fn git_dir(dir: &Path) -> Option<PathBuf> {
    let dot_git = dir.join(".git");
    let metadata = fs::metadata(&dot_git).ok()?;
    if metadata.is_dir() {
        return fs::canonicalize(&dot_git).ok();
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let target = text.trim().strip_prefix("gitdir:")?.trim();
    fs::canonicalize(dir.join(target)).ok()
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
