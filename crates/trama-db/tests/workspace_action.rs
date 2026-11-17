//! A ação "abrir ou criar workspace" e a consulta de disponibilidade que diz antes o que ela vai
//! fazer num diretório.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use tempfile::TempDir;
use trama_core::{CheckoutId, Identity, WorkspaceId};
use trama_db::{Db, WorkspaceAvailability};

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
