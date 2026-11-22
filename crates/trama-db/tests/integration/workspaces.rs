//! Abrir qualquer diretório como workspace: marcador, git common dir, pasta movida, cópia,
//! diretório sem escrita, checkout indisponível, nome, renomeação e ordem.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::git;
use tempfile::TempDir;
use trama_core::{Availability, FixedClock, Identity, Vcs, WorkspaceId};
use trama_db::{Db, DbError};

struct Env {
    dir: TempDir,
    clock: Arc<FixedClock>,
    db: Db,
}

fn env() -> Env {
    let (dir, clock, db) = common::temp_db();
    Env { dir, clock, db }
}

impl Env {
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::create_dir_all(&path).unwrap();
        fs::canonicalize(path).unwrap()
    }
}

fn marker_path(root: &Path) -> PathBuf {
    root.join(".trama").join("checkout.local.json")
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

#[test]
fn a_directory_without_git_or_remote_becomes_a_workspace_with_one_checkout_and_a_marker() {
    let mut env = env();
    let root = env.folder("notas");

    let opened = env.db.open_workspace(&root).unwrap();

    assert!(opened.warnings.is_empty());
    assert_eq!(opened.checkout.root, root);
    assert_eq!(opened.checkout.vcs, Vcs::None);
    assert_eq!(opened.checkout.git_common_dir, None);
    assert_eq!(opened.checkout.identity, Identity::Marker);
    assert_eq!(opened.checkout.workspace_id, opened.workspace.id);
    assert_eq!(
        env.db.checkouts(opened.workspace.id).unwrap(),
        std::slice::from_ref(&opened.checkout)
    );
    let marker = fs::read_to_string(marker_path(&root)).unwrap();
    assert!(marker.contains(&opened.workspace.id.to_string()));
    assert!(marker.contains(&opened.checkout.id.to_string()));
    let gitignore = fs::read_to_string(root.join(".trama").join(".gitignore")).unwrap();
    assert_eq!(gitignore, "checkout.local.json\n");
}

#[test]
fn the_marker_stays_out_of_git_while_the_rest_of_dot_trama_can_be_versioned() {
    let mut env = env();
    let repo = env.folder("repo");
    git(&repo, &["init", "-q"]);

    env.db.open_workspace(&repo).unwrap();

    let ignored = common::git_command(&repo)
        .args(["check-ignore", "-q", ".trama/checkout.local.json"])
        .status()
        .unwrap();
    assert!(ignored.success(), "o marcador fica fora do git");
    let status = git(&repo, &["status", "--porcelain", "--untracked-files=all"]);
    assert_eq!(status.trim(), "?? .trama/.gitignore");
}

#[test]
fn reopening_or_moving_the_directory_keeps_the_workspace_and_updates_only_the_path() {
    let mut env = env();
    let root = env.folder("projeto");
    let first = env.db.open_workspace(&root).unwrap();

    let again = env.db.open_workspace(&root).unwrap();
    assert_eq!(again.checkout.id, first.checkout.id);
    assert_eq!(again.workspace.id, first.workspace.id);

    let moved = env.dir.path().join("em-outro-lugar");
    fs::rename(&root, &moved).unwrap();
    let after_move = env.db.open_workspace(&moved).unwrap();

    assert_eq!(after_move.checkout.id, first.checkout.id);
    assert_eq!(after_move.workspace.id, first.workspace.id);
    assert_eq!(after_move.checkout.root, fs::canonicalize(&moved).unwrap());
    assert_eq!(after_move.workspace.name, "projeto");
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
    assert_eq!(env.db.checkouts(first.workspace.id).unwrap().len(), 1);
}

#[test]
fn another_worktree_of_the_same_repository_joins_the_same_workspace_as_another_checkout() {
    let mut env = env();
    let repo = env.folder("repo");
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    git(
        &repo,
        &["worktree", "add", "-q", "../feature", "-b", "feature"],
    );
    let worktree = fs::canonicalize(env.dir.path().join("feature")).unwrap();

    let main = env.db.open_workspace(&repo).unwrap();
    let other = env.db.open_workspace(&worktree).unwrap();

    assert_eq!(other.workspace.id, main.workspace.id);
    assert_ne!(other.checkout.id, main.checkout.id);
    assert_eq!(main.checkout.vcs, Vcs::Git);
    assert_eq!(other.checkout.vcs, Vcs::Git);
    let common = fs::canonicalize(repo.join(".git")).unwrap();
    assert_eq!(
        main.checkout.git_common_dir.as_deref(),
        Some(common.as_path())
    );
    assert_eq!(
        other.checkout.git_common_dir.as_deref(),
        Some(common.as_path())
    );
    let checkouts = env.db.checkouts(main.workspace.id).unwrap();
    assert_eq!(checkouts.len(), 2);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
}

#[test]
fn a_copy_whose_original_still_exists_with_the_same_marker_gets_new_ids() {
    let mut env = env();
    let original = env.folder("original");
    let first = env.db.open_workspace(&original).unwrap();
    let copy = env.dir.path().join("copia");
    copy_dir(&original, &copy);

    let copied = env.db.open_workspace(&copy).unwrap();

    assert_ne!(copied.checkout.id, first.checkout.id);
    assert_ne!(copied.workspace.id, first.workspace.id);
    let copy_marker = fs::read_to_string(marker_path(&copy)).unwrap();
    assert!(copy_marker.contains(&copied.checkout.id.to_string()));
    let reopened = env.db.open_workspace(&original).unwrap();
    assert_eq!(reopened.checkout.id, first.checkout.id);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 2);
}

#[cfg(unix)]
#[test]
fn a_read_only_directory_is_identified_by_its_canonical_path_with_a_warning() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = env();
    let root = env.folder("somente-leitura");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();

    let first = env.db.open_workspace(&root);
    let second = env.db.open_workspace(&root);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let (first, second) = (first.unwrap(), second.unwrap());

    assert_eq!(first.checkout.identity, Identity::PathFallback);
    assert_eq!(first.warnings.len(), 1);
    assert!(!marker_path(&root).exists());
    assert_eq!(second.checkout.id, first.checkout.id);
    assert_eq!(second.workspace.id, first.workspace.id);
}

#[test]
fn a_checkout_whose_registered_path_is_gone_is_unavailable() {
    let mut env = env();
    let root = env.folder("temporario");
    let opened = env.db.open_workspace(&root).unwrap();
    assert_eq!(
        env.db.checkout_availability(opened.checkout.id).unwrap(),
        Availability::Available
    );

    fs::remove_dir_all(&root).unwrap();

    assert_eq!(
        env.db.checkout_availability(opened.checkout.id).unwrap(),
        Availability::Unavailable
    );
}

#[test]
fn the_default_name_is_the_folder_of_the_first_checkout() {
    let mut env = env();
    let repo = env.folder("meu-app");
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    git(
        &repo,
        &["worktree", "add", "-q", "../outra-pasta", "-b", "outra"],
    );

    let first = env.db.open_workspace(&repo).unwrap();
    let second = env
        .db
        .open_workspace(&env.dir.path().join("outra-pasta"))
        .unwrap();

    assert_eq!(first.workspace.name, "meu-app");
    assert_eq!(second.workspace.name, "meu-app");
}

#[test]
fn a_workspace_can_be_renamed_and_the_name_persists() {
    let mut env = env();
    let root = env.folder("pasta");
    let opened = env.db.open_workspace(&root).unwrap();

    let renamed = env
        .db
        .rename_workspace(opened.workspace.id, "  Trama  ")
        .unwrap();
    assert_eq!(renamed.name, "Trama");
    assert!(matches!(
        env.db.rename_workspace(opened.workspace.id, "   "),
        Err(DbError::EmptyName)
    ));
    assert!(matches!(
        env.db.rename_workspace(WorkspaceId::new(), "outro"),
        Err(DbError::NotFound { .. })
    ));

    let path = env.dir.path().join("trama.db");
    drop(env.db);
    let mut db = Db::open(&path, env.clock.clone()).unwrap();
    assert_eq!(db.workspace(opened.workspace.id).unwrap().name, "Trama");
    let reopened = db.open_workspace(&root).unwrap();
    assert_eq!(
        reopened.workspace.name, "Trama",
        "reabrir não volta ao nome da pasta"
    );
}

#[test]
fn workspaces_are_listed_with_the_last_opened_first() {
    let mut env = env();
    let first = env.folder("primeiro");
    let second = env.folder("segundo");
    let a = env.db.open_workspace(&first).unwrap().workspace.id;
    env.clock.advance(1_000);
    let b = env.db.open_workspace(&second).unwrap().workspace.id;
    env.clock.advance(1_000);
    env.db.open_workspace(&first).unwrap();

    let order: Vec<_> = env
        .db
        .list_workspaces()
        .unwrap()
        .into_iter()
        .map(|workspace| workspace.id)
        .collect();

    assert_eq!(order, [a, b]);
}

#[test]
fn a_file_or_a_path_under_a_file_is_not_a_directory_to_open() {
    let mut env = env();
    let file = env.dir.path().join("arquivo.txt");
    fs::write(&file, "texto").unwrap();

    assert!(matches!(
        env.db.open_workspace(&file),
        Err(DbError::InvalidDirectory { .. })
    ));
    assert!(matches!(
        env.db.open_workspace(&file.join("sub")),
        Err(DbError::InvalidDirectory { .. })
    ));
    assert!(matches!(
        env.db.workspace_availability(&file),
        Err(DbError::InvalidDirectory { .. })
    ));
    assert!(env.db.list_workspaces().unwrap().is_empty());
}

#[test]
fn a_new_folder_at_the_path_of_a_moved_checkout_gets_its_own_ids_and_the_moved_one_keeps_them() {
    let mut env = env();
    let original = env.folder("projeto");
    let first = env.db.open_workspace(&original).unwrap();
    let moved = env.dir.path().join("movido");
    fs::rename(&original, &moved).unwrap();
    let newcomer = env.folder("projeto");

    let at_old_path = env.db.open_workspace(&newcomer).unwrap();
    let after_move = env.db.open_workspace(&moved).unwrap();

    assert_ne!(at_old_path.checkout.id, first.checkout.id);
    assert_ne!(at_old_path.workspace.id, first.workspace.id);
    assert_eq!(after_move.checkout.id, first.checkout.id);
    assert_eq!(after_move.workspace.id, first.workspace.id);
    assert_eq!(after_move.checkout.root, fs::canonicalize(&moved).unwrap());
}

#[test]
fn without_a_marker_the_git_common_dir_decides_before_the_registered_path() {
    let mut env = env();
    let first_repo = env.folder("primeiro");
    git(&first_repo, &["init", "-q"]);
    git(
        &first_repo,
        &["commit", "-q", "--allow-empty", "-m", "inicio"],
    );
    git(&first_repo, &["worktree", "add", "-q", "../wt", "-b", "wt"]);
    let worktree = fs::canonicalize(env.dir.path().join("wt")).unwrap();
    let old = env.db.open_workspace(&worktree).unwrap();
    git(&first_repo, &["worktree", "remove", "--force", "../wt"]);
    let second_repo = env.folder("segundo");
    git(&second_repo, &["init", "-q"]);
    git(
        &second_repo,
        &["commit", "-q", "--allow-empty", "-m", "inicio"],
    );
    git(
        &second_repo,
        &["worktree", "add", "-q", "../wt", "-b", "wt"],
    );
    let second = env.db.open_workspace(&second_repo).unwrap();

    let reused_path = env.db.open_workspace(&worktree).unwrap();

    assert_eq!(reused_path.workspace.id, second.workspace.id);
    assert_ne!(reused_path.checkout.id, old.checkout.id);
    assert_eq!(env.db.checkouts(second.workspace.id).unwrap().len(), 2);
    assert_eq!(
        env.db.checkouts(old.workspace.id).unwrap(),
        std::slice::from_ref(&old.checkout)
    );
}

#[test]
fn a_checkout_is_read_by_id_and_the_workspace_root_is_the_path_of_the_root_checkout() {
    let mut env = env();
    let repo = env.folder("repo");
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    git(
        &repo,
        &["worktree", "add", "-q", "../feature", "-b", "feature"],
    );
    let worktree = fs::canonicalize(env.dir.path().join("feature")).unwrap();
    let main = env.db.open_workspace(&repo).unwrap();
    let other = env.db.open_workspace(&worktree).unwrap();

    assert_eq!(env.db.checkout(other.checkout.id).unwrap(), other.checkout);
    assert_eq!(
        env.db.workspace_root(other.workspace.id).unwrap(),
        Some(repo)
    );
    assert_eq!(env.db.workspace_root(WorkspaceId::new()).unwrap(), None);
    let missing = env.db.checkout(trama_core::CheckoutId::new());
    assert!(
        matches!(
            missing,
            Err(DbError::NotFound {
                entity: "checkout",
                ..
            })
        ),
        "{missing:?}"
    );
    assert_eq!(main.workspace.id, other.workspace.id);
}
