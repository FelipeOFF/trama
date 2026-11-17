//! Repositórios de um workspace: pasta com `.git` direto nela, worktree git ligado, subpasta e
//! repositório bare de fora, listagem com disponibilidade e persistência.

mod common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::git;
use tempfile::TempDir;
use trama_core::{Availability, FixedClock, Vcs};
use trama_db::Db;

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

    let opened = env.db.open_dir(&repo).unwrap();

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

    let opened = env.db.open_dir(&worktree).unwrap();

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

    let main = env.db.open_dir(&repo).unwrap();
    let linked = env.db.open_dir(&worktree).unwrap();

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
    let linked = other.db.open_dir(&worktree).unwrap();
    let main = other.db.open_dir(&repo).unwrap();
    let listed = other.db.repositories(linked.workspace.id).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(main.workspace.id, linked.workspace.id);
    assert_eq!(main.checkout.repository_id, linked.checkout.repository_id);
    assert_eq!(main.checkout.repository_id, Some(listed[0].repository.id));
}

#[test]
fn a_subfolder_of_a_repository_without_its_own_dot_git_is_not_part_of_it() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let src = env.folder("app/src");
    let repository = env.db.open_dir(&repo).unwrap();

    let opened = env.db.open_dir(&src).unwrap();

    assert_eq!(opened.checkout.vcs, Vcs::None);
    assert_eq!(opened.checkout.git_common_dir, None);
    assert_eq!(opened.checkout.repository_id, None);
    assert_ne!(opened.workspace.id, repository.workspace.id);
    assert!(env.db.repositories(opened.workspace.id).unwrap().is_empty());
    assert_eq!(
        env.db.repositories(repository.workspace.id).unwrap().len(),
        1
    );
}

#[test]
fn a_bare_repository_is_not_a_repository() {
    let mut env = env();
    let bare = env.folder("store.git");
    git(&bare, &["init", "-q", "--bare"]);
    assert!(bare.join("HEAD").is_file());

    let opened = env.db.open_dir(&bare).unwrap();

    assert_eq!(opened.checkout.vcs, Vcs::None);
    assert_eq!(opened.checkout.repository_id, None);
    assert!(env.db.repositories(opened.workspace.id).unwrap().is_empty());
}

#[test]
fn a_repository_whose_folder_is_gone_is_listed_as_unavailable() {
    let mut env = env();
    let repo = env.folder("app");
    git(&repo, &["init", "-q"]);
    let opened = env.db.open_dir(&repo).unwrap();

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
    let main = env.db.open_dir(&repo).unwrap();
    env.clock.advance(1_000);
    let linked = env.db.open_dir(&worktree).unwrap();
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
