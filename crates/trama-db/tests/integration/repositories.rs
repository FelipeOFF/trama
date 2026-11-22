//! Repositórios de um workspace: pasta com `.git` direto nela, worktree git ligado, subpasta e
//! repositório bare de fora, listagem com disponibilidade e persistência.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::git;
use rusqlite::{Connection, params};
use tempfile::TempDir;
use trama_core::{Availability, CheckoutId, FixedClock, Vcs, WorkspaceId};
use trama_db::{Db, MIGRATIONS};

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

#[test]
fn a_directory_with_a_dot_git_folder_registers_its_root_as_a_repository_of_the_workspace() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);

    let opened = env.db.open_workspace(&repo).unwrap();

    let listed = env.db.repositories(opened.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    let repository = &listed[0].repository;
    assert_eq!(repository.workspace_id, opened.workspace.id);
    assert_eq!(
        repository.path,
        PathBuf::new(),
        "a raiz do próprio workspace"
    );
    assert_eq!(
        repository.git_common_dir,
        fs::canonicalize(repo.join(".git")).unwrap()
    );
    assert_eq!(&repository.id.to_string()[14..15], "4", "UUID v4");
    assert_eq!(listed[0].availability, Availability::Available);
    assert_eq!(opened.checkout.repository_id, Some(repository.id));
}

/// Um repositório com um commit e um worktree git ligado em `feature`, irmão dele.
fn repo_with_worktree(env: &Env) -> (PathBuf, PathBuf) {
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    git(
        &repo,
        &["worktree", "add", "-q", "../feature", "-b", "feature"],
    );
    let worktree = fs::canonicalize(env.dir.path().join("feature")).unwrap();
    assert!(worktree.join(".git").is_file());
    (repo, worktree)
}

#[test]
fn a_linked_worktree_with_a_dot_git_file_registers_its_root_with_the_shared_common_dir() {
    let mut env = env();
    let (repo, worktree) = repo_with_worktree(&env);

    let opened = env.db.open_workspace(&worktree).unwrap();

    let listed = env.db.repositories(opened.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    let repository = &listed[0].repository;
    assert_eq!(repository.path, PathBuf::new());
    assert_eq!(
        repository.git_common_dir,
        fs::canonicalize(repo.join(".git")).unwrap()
    );
    assert_eq!(listed[0].availability, Availability::Available);
    assert_eq!(opened.checkout.repository_id, Some(repository.id));
}

#[test]
fn a_linked_worktree_is_the_same_repository_as_the_main_checkout_whatever_opens_first() {
    let mut env = env();
    let (repo, worktree) = repo_with_worktree(&env);

    let main = env.db.open_workspace(&repo).unwrap();
    let linked = env.db.open_workspace(&worktree).unwrap();

    assert_eq!(linked.workspace.id, main.workspace.id);
    assert_ne!(linked.checkout.id, main.checkout.id);
    let listed = env.db.repositories(main.workspace.id).unwrap();
    assert_eq!(listed.len(), 1, "um repositório para os dois diretórios");
    let repository = &listed[0].repository;
    assert_eq!(repository.path, PathBuf::new());
    assert_eq!(main.checkout.repository_id, Some(repository.id));
    assert_eq!(linked.checkout.repository_id, Some(repository.id));

    let mut other = self::env();
    let (repo, worktree) = repo_with_worktree(&other);
    let linked = other.db.open_workspace(&worktree).unwrap();
    let main = other.db.open_workspace(&repo).unwrap();
    let listed = other.db.repositories(linked.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(main.workspace.id, linked.workspace.id);
    assert_eq!(main.checkout.repository_id, linked.checkout.repository_id);
    assert_eq!(main.checkout.repository_id, Some(listed[0].repository.id));
}

#[test]
fn a_subfolder_of_a_repository_without_its_own_dot_git_is_not_registered_as_part_of_it() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let src = env.folder("app/src");
    let repository = env.db.open_workspace(&repo).unwrap();

    let opened = env.db.open_workspace(&src).unwrap();

    assert_eq!(opened.workspace.id, repository.workspace.id);
    assert_eq!(opened.checkout.id, repository.checkout.id);
    assert_eq!(
        env.db.checkouts(repository.workspace.id).unwrap().len(),
        1,
        "a subpasta não vira checkout"
    );
    let listed = env.db.repositories(repository.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository.path, PathBuf::new());
}

#[test]
fn a_bare_repository_is_not_a_repository() {
    let mut env = env();
    let bare = env.folder("store.git");
    git(&bare, &["init", "-q", "--bare"]);
    assert!(bare.join("HEAD").is_file());

    let opened = env.db.open_workspace(&bare).unwrap();

    assert_eq!(opened.checkout.vcs, Vcs::None);
    assert_eq!(opened.checkout.repository_id, None);
    assert!(env.db.repositories(opened.workspace.id).unwrap().is_empty());
}

#[test]
fn a_repository_whose_folder_is_gone_is_listed_as_unavailable() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let opened = env.db.open_workspace(&repo).unwrap();

    fs::remove_dir_all(&repo).unwrap();

    let listed = env.db.repositories(opened.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository.path, PathBuf::new());
    assert_eq!(listed[0].availability, Availability::Unavailable);
}

#[test]
fn repositories_and_the_link_of_each_checkout_survive_reopening_the_database() {
    let mut env = env();
    let (repo, worktree) = repo_with_worktree(&env);
    let main = env.db.open_workspace(&repo).unwrap();
    env.clock.advance(1_000);
    let linked = env.db.open_workspace(&worktree).unwrap();
    let before = env.db.repositories(main.workspace.id).unwrap();

    drop(env.db);
    let db = Db::open(&env.dir.path().join("trama.db"), env.clock.clone()).unwrap();

    assert_eq!(db.repositories(main.workspace.id).unwrap(), before);
    let repository = Some(before[0].repository.id);
    let links: Vec<_> = db
        .checkouts(main.workspace.id)
        .unwrap()
        .into_iter()
        .map(|checkout| (checkout.id, checkout.repository_id))
        .collect();
    assert_eq!(
        links,
        [
            (main.checkout.id, repository),
            (linked.checkout.id, repository)
        ]
    );
}

#[test]
fn moving_a_repository_and_opening_it_again_keeps_the_repository_and_follows_its_common_dir() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let first = env.db.open_workspace(&repo).unwrap();
    let before = env.db.repositories(first.workspace.id).unwrap();
    let moved = env.dir.path().join("app-movido");
    fs::rename(&repo, &moved).unwrap();

    let again = env.db.open_workspace(&moved).unwrap();

    assert_eq!(again.workspace.id, first.workspace.id);
    let listed = env.db.repositories(first.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository.id, before[0].repository.id);
    assert_eq!(listed[0].repository.path, PathBuf::new());
    assert_eq!(
        listed[0].repository.git_common_dir,
        fs::canonicalize(moved.join(".git")).unwrap()
    );
    assert_eq!(listed[0].availability, Availability::Available);
    assert_eq!(again.checkout.repository_id, Some(before[0].repository.id));
}

#[test]
fn a_folder_that_gains_a_dot_git_after_being_opened_becomes_a_repository_on_the_next_open() {
    let mut env = env();
    let root = env.folder("notas");
    let first = env.db.open_workspace(&root).unwrap();
    assert!(env.db.repositories(first.workspace.id).unwrap().is_empty());
    git(&root, &["init", "-q"]);

    let again = env.db.open_workspace(&root).unwrap();

    assert_eq!(again.checkout.id, first.checkout.id);
    assert_eq!(again.checkout.vcs, Vcs::Git);
    let listed = env.db.repositories(first.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository.path, PathBuf::new());
    assert_eq!(again.checkout.repository_id, Some(listed[0].repository.id));
}

#[test]
fn a_workspace_from_an_m1_database_registers_its_repository_when_its_checkout_is_opened_again() {
    let env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let common = fs::canonicalize(repo.join(".git")).unwrap();
    let path = env.dir.path().join("m1.db");
    let (workspace, checkout) = (WorkspaceId::new(), CheckoutId::new());
    {
        // Um banco gravado pelo M1: schema na versão 5, com um workspace e o checkout dele
        // identificado pelo caminho, sem marcador no diretório.
        let conn = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..5] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 5).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, created_at, last_opened_at) VALUES (?1, 'app', 0, 0)",
            [workspace.as_bytes()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO checkouts (id, workspace_id, root_path, vcs, git_common_dir, identity,
             created_at, last_opened_at) VALUES (?1, ?2, ?3, 'git', ?4, 'path', 0, 0)",
            params![
                checkout.as_bytes(),
                workspace.as_bytes(),
                repo.to_str().unwrap(),
                common.to_str().unwrap()
            ],
        )
        .unwrap();
    }
    let mut db = Db::open(&path, env.clock).unwrap();

    let opened = db.open_workspace(&repo).unwrap();

    assert_eq!(opened.workspace.id, workspace);
    assert_eq!(opened.checkout.id, checkout);
    let listed = db.repositories(workspace).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository.path, PathBuf::new());
    assert_eq!(listed[0].repository.git_common_dir, common);
    assert_eq!(opened.checkout.repository_id, Some(listed[0].repository.id));
}
