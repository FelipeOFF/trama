//! Detecção do repositório git que contém um diretório, sem chamar o binário do git.

use std::fs;
use std::path::{Path, PathBuf};

/// O git common dir do repositório que contém `dir`, ou `None` fora de um repositório.
///
/// Sobe pelos ancestrais procurando `.git`. Um diretório `.git` é o próprio common dir. Um
/// arquivo `.git` (worktree ou submódulo) aponta com `gitdir:` para o diretório do worktree, e
/// o `commondir` dentro dele aponta para o common dir compartilhado.
pub(crate) fn common_dir(dir: &Path) -> Option<PathBuf> {
    dir.ancestors().find_map(|ancestor| {
        let dot_git = ancestor.join(".git");
        let metadata = fs::metadata(&dot_git).ok()?;
        if metadata.is_dir() {
            return fs::canonicalize(&dot_git).ok();
        }
        let text = fs::read_to_string(&dot_git).ok()?;
        let target = text.trim().strip_prefix("gitdir:")?.trim();
        let git_dir = fs::canonicalize(ancestor.join(target)).ok()?;
        match fs::read_to_string(git_dir.join("commondir")) {
            Ok(common) => fs::canonicalize(git_dir.join(common.trim())).ok(),
            Err(_) => Some(git_dir),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_outside_git_has_no_common_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(common_dir(dir.path()), None);
    }

    #[test]
    fn a_dot_git_directory_is_the_common_dir_for_the_repository_and_its_subdirectories() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join(".git")).unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        let expected = fs::canonicalize(dir.path().join(".git")).unwrap();
        assert_eq!(common_dir(dir.path()), Some(expected.clone()));
        assert_eq!(common_dir(&dir.path().join("src")), Some(expected));
    }

    #[test]
    fn a_worktree_file_points_through_commondir_to_the_shared_common_dir() {
        let dir = tempfile::tempdir().unwrap();
        let common = dir.path().join("repo/.git");
        let worktree_git = common.join("worktrees/feature");
        fs::create_dir_all(&worktree_git).unwrap();
        fs::write(worktree_git.join("commondir"), "../..\n").unwrap();
        let worktree = dir.path().join("feature");
        fs::create_dir(&worktree).unwrap();
        fs::write(
            worktree.join(".git"),
            format!("gitdir: {}\n", worktree_git.display()),
        )
        .unwrap();

        assert_eq!(
            common_dir(&worktree),
            Some(fs::canonicalize(&common).unwrap())
        );
    }
}
