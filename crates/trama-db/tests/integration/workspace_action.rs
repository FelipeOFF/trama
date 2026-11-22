//! A ação "abrir ou criar workspace" e a consulta de disponibilidade que diz antes o que ela vai
//! fazer num diretório.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::git;
use tempfile::TempDir;
use trama_core::{Availability, CheckoutId, Identity, WorkspaceId};
use trama_db::{Db, DbError, WorkspaceAvailability, WorkspaceUnavailable};

struct Env {
    dir: TempDir,
    db: Db,
}

fn env() -> Env {
    let (dir, _clock, db) = common::temp_db();
    Env { dir, db }
}

impl Env {
    /// Um caminho canônico dentro do diretório temporário, sem criar nada.
    fn path(&self, name: &str) -> PathBuf {
        fs::canonicalize(self.dir.path()).unwrap().join(name)
    }
}

/// Grava em `root` o marcador como o M1 gravava, na versão 1 do formato.
fn write_m1_marker(root: &Path, workspace: WorkspaceId, checkout: CheckoutId) {
    fs::create_dir_all(root.join(".trama")).unwrap();
    fs::write(
        root.join(".trama").join("checkout.local.json"),
        format!(
            "{{\n  \"version\": 1,\n  \"workspace_id\": \"{workspace}\",\n  \"checkout_id\": \"{checkout}\"\n}}\n"
        ),
    )
    .unwrap();
}

#[test]
fn in_a_missing_directory_the_action_creates_the_directory_and_a_workspace_rooted_there() {
    let mut env = env();
    let target = env.path("novo/workspace");

    assert_eq!(
        env.db.workspace_availability(&target).unwrap(),
        WorkspaceAvailability::Create
    );
    let opened = env.db.open_workspace(&target).unwrap();

    assert!(target.is_dir());
    assert_eq!(opened.checkout.root, target);
    assert_eq!(opened.checkout.workspace_id, opened.workspace.id);
    assert_eq!(opened.checkout.identity, Identity::Marker);
    assert_eq!(opened.workspace.name, "workspace");
    assert!(opened.repositories.is_empty());
    assert!(opened.warnings.is_empty());
    assert_eq!(env.db.list_workspaces().unwrap(), [opened.workspace]);
}

#[test]
fn the_workspace_marker_keeps_the_workspace_when_its_directory_is_moved() {
    let mut env = env();
    let root = env.path("acme");
    let created = env.db.open_workspace(&root).unwrap();
    let moved = env.path("acme-movido");
    fs::rename(&root, &moved).unwrap();

    assert_eq!(
        env.db.workspace_availability(&moved).unwrap(),
        WorkspaceAvailability::Open {
            workspace: created.workspace.id
        }
    );
    let opened = env.db.open_workspace(&moved).unwrap();

    assert_eq!(opened.workspace.id, created.workspace.id);
    assert_eq!(opened.checkout.id, created.checkout.id);
    assert_eq!(opened.checkout.root, moved);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
}

#[test]
fn a_marker_written_by_m1_is_still_read_and_recognizes_the_same_workspace() {
    let mut env = env();
    let root = env.path("notas");
    let created = env.db.open_workspace(&root).unwrap();
    write_m1_marker(&root, created.workspace.id, created.checkout.id);
    let moved = env.path("notas-movidas");
    fs::rename(&root, &moved).unwrap();

    assert_eq!(
        env.db.workspace_availability(&moved).unwrap(),
        WorkspaceAvailability::Open {
            workspace: created.workspace.id
        }
    );
    let opened = env.db.open_workspace(&moved).unwrap();

    assert_eq!(opened.workspace.id, created.workspace.id);
    assert_eq!(opened.checkout.id, created.checkout.id);
    assert_eq!(opened.checkout.identity, Identity::Marker);
    assert!(opened.warnings.is_empty());
    let moved_again = env.path("notas-de-novo");
    fs::rename(&moved, &moved_again).unwrap();
    let again = env.db.open_workspace(&moved_again).unwrap();
    assert_eq!(again.checkout.id, created.checkout.id);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
}

#[cfg(unix)]
#[test]
fn an_m1_marker_that_cannot_be_rewritten_still_identifies_the_checkout_without_a_warning() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = env();
    let root = env.path("antigo");
    let created = env.db.open_workspace(&root).unwrap();
    write_m1_marker(&root, created.workspace.id, created.checkout.id);
    let moved = env.path("antigo-movido");
    fs::rename(&root, &moved).unwrap();
    let dot_trama = moved.join(".trama");
    fs::set_permissions(&dot_trama, fs::Permissions::from_mode(0o555)).unwrap();

    let opened = env.db.open_workspace(&moved);
    fs::set_permissions(&dot_trama, fs::Permissions::from_mode(0o755)).unwrap();
    let opened = opened.unwrap();

    assert_eq!(opened.checkout.id, created.checkout.id);
    assert_eq!(opened.checkout.identity, Identity::Marker);
    assert!(opened.warnings.is_empty());
}

#[test]
fn in_a_subfolder_of_a_workspace_that_is_not_a_repository_the_action_opens_the_workspace_above() {
    let mut env = env();
    let root = env.path("acme");
    let created = env.db.open_workspace(&root).unwrap();
    let sub = root.join("docs").join("notas");
    fs::create_dir_all(&sub).unwrap();

    assert_eq!(
        env.db.workspace_availability(&sub).unwrap(),
        WorkspaceAvailability::OpenEnclosing {
            workspace: created.workspace.id,
            checkout_root: root.clone(),
        }
    );
    let opened = env.db.open_workspace(&sub).unwrap();

    assert_eq!(opened.workspace.id, created.workspace.id);
    assert_eq!(opened.checkout.id, created.checkout.id);
    assert_eq!(opened.checkout.root, root);
    assert!(
        !sub.join(".trama").exists(),
        "a subpasta não ganha marcador"
    );
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
    assert_eq!(env.db.checkouts(created.workspace.id).unwrap().len(), 1);
}

/// A consulta diz que a ação está indisponível com `reason`, e a ação, chamada mesmo assim,
/// devolve o mesmo motivo sem gravar nada no banco.
fn assert_unavailable(env: &mut Env, dir: &Path, reason: &WorkspaceUnavailable) {
    let workspaces = env.db.list_workspaces().unwrap();
    assert_eq!(
        env.db.workspace_availability(dir).unwrap(),
        WorkspaceAvailability::Unavailable(reason.clone())
    );
    match env.db.open_workspace(dir) {
        Err(DbError::WorkspaceUnavailable(refused)) => assert_eq!(&refused, reason),
        other => panic!("a ação devia ficar indisponível: {other:?}"),
    }
    assert_eq!(env.db.list_workspaces().unwrap(), workspaces);
}

#[test]
fn in_a_subfolder_of_a_repository_without_a_workspace_the_action_is_unavailable_with_its_root() {
    let mut env = env();
    let repo = env.path("app");
    let src = repo.join("src");
    fs::create_dir_all(&src).unwrap();
    git(&repo, &["init", "-q"]);
    let missing = repo.join("novo");

    for dir in [&src, &missing] {
        let reason = WorkspaceUnavailable::InsideRepository {
            dir: dir.clone(),
            repository_root: repo.clone(),
        };
        assert_unavailable(&mut env, dir, &reason);
    }

    assert!(env.db.list_workspaces().unwrap().is_empty());
    assert!(!missing.exists(), "a ação não cria o diretório");
    assert!(!src.join(".trama").exists());
    assert!(!repo.join(".trama").exists());
}

#[test]
fn creating_a_workspace_inside_another_is_unavailable_with_the_workspace_around_it() {
    let mut env = env();
    let root = env.path("acme");
    let outer = env.db.open_workspace(&root).unwrap();
    let inner = root.join("clientes").join("novo");

    let reason = WorkspaceUnavailable::InsideWorkspace {
        dir: inner.clone(),
        workspace: outer.workspace.id,
        checkout_root: root.clone(),
    };
    assert_unavailable(&mut env, &inner, &reason);

    assert!(
        !root.join("clientes").exists(),
        "a ação não cria o diretório"
    );
    assert_eq!(env.db.list_workspaces().unwrap(), [outer.workspace]);
}

#[test]
fn the_result_brings_the_repositories_of_the_workspace_with_their_availability() {
    let mut env = env();
    let repo = env.path("app");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);

    let opened = env.db.open_workspace(&repo).unwrap();

    assert_eq!(opened.repositories.len(), 1);
    assert_eq!(opened.repositories[0].repository.path, PathBuf::new());
    assert_eq!(opened.repositories[0].availability, Availability::Available);
    assert_eq!(
        opened.checkout.repository_id,
        Some(opened.repositories[0].repository.id)
    );
    assert_eq!(
        opened.repositories,
        env.db.repositories(opened.workspace.id).unwrap()
    );
}

#[test]
fn a_repository_between_the_folder_and_the_workspace_around_it_does_not_make_it_unavailable() {
    let mut env = env();
    let root = env.path("acme");
    let outer = env.db.open_workspace(&root).unwrap();
    let repo = root.join("clientes").join("web");
    let src = repo.join("src");
    fs::create_dir_all(&src).unwrap();
    git(&repo, &["init", "-q"]);

    assert_eq!(
        env.db.workspace_availability(&src).unwrap(),
        WorkspaceAvailability::OpenEnclosing {
            workspace: outer.workspace.id,
            checkout_root: root.clone(),
        }
    );
    let opened = env.db.open_workspace(&src).unwrap();

    assert_eq!(opened.workspace.id, outer.workspace.id);
    assert_eq!(opened.checkout.id, outer.checkout.id);
}

#[test]
fn in_a_subfolder_of_a_worktree_of_a_repository_in_a_workspace_the_action_opens_that_workspace() {
    let mut env = env();
    let repo = env.path("app");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
    git(
        &repo,
        &["worktree", "add", "-q", "../feature", "-b", "feature"],
    );
    let worktree = env.path("feature");
    let src = worktree.join("src");
    fs::create_dir_all(&src).unwrap();
    let main = env.db.open_workspace(&repo).unwrap();

    assert_eq!(
        env.db.workspace_availability(&src).unwrap(),
        WorkspaceAvailability::OpenEnclosing {
            workspace: main.workspace.id,
            checkout_root: worktree.clone(),
        }
    );
    let opened = env.db.open_workspace(&src).unwrap();

    assert_eq!(opened.workspace.id, main.workspace.id);
    assert_eq!(opened.checkout.root, worktree);
    assert_eq!(opened.checkout.repository_id, main.checkout.repository_id);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
}

#[test]
fn a_repository_inside_a_repository_without_a_workspace_can_become_a_workspace() {
    let mut env = env();
    let outer = env.path("monorepo");
    let inner = outer.join("vendor").join("lib");
    fs::create_dir_all(&inner).unwrap();
    git(&outer, &["init", "-q"]);
    git(&inner, &["init", "-q"]);

    assert_eq!(
        env.db.workspace_availability(&inner).unwrap(),
        WorkspaceAvailability::Create
    );
    let opened = env.db.open_workspace(&inner).unwrap();

    assert_eq!(opened.checkout.root, inner);
    assert_eq!(opened.repositories.len(), 1);
}
