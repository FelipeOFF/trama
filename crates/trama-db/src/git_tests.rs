// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn a_directory_outside_git_has_no_common_dir() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(common_dir(dir.path()), None);
}

#[test]
fn a_dot_git_directory_is_the_common_dir_of_its_folder_and_not_of_the_subfolders() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(".git")).unwrap();
    fs::create_dir(dir.path().join("src")).unwrap();
    let expected = fs::canonicalize(dir.path().join(".git")).unwrap();
    assert_eq!(common_dir(dir.path()), Some(expected));
    assert_eq!(common_dir(&dir.path().join("src")), None);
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
