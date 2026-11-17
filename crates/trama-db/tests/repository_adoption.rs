//! A adoção: abrir um workspace que contém um repositório de outro workspace traz o repositório,
//! com os checkouts e as threads; e abrir direto um repositório leva ao workspace dele.

mod common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::git;
use tempfile::TempDir;
use trama_core::{CheckoutId, RepositoryId, ThreadId, WorkspaceId};
use trama_db::{Db, ListedRepository};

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

    /// Uma pasta nova, pelo caminho canônico.
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.path(name);
        fs::create_dir_all(&path).unwrap();
        path
    }

    /// Um repositório git novo, com um commit.
    fn repo(&self, name: &str) -> PathBuf {
        let repo = self.folder(name);
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
        repo
    }

    /// Os ids dos checkouts do repositório no workspace.
    fn checkouts_of(
        &self,
        workspace: WorkspaceId,
        repository: RepositoryId,
    ) -> BTreeSet<CheckoutId> {
        self.db
            .checkouts(workspace)
            .unwrap()
            .into_iter()
            .filter(|checkout| checkout.repository_id == Some(repository))
            .map(|checkout| checkout.id)
            .collect()
    }

    /// Os ids das threads do workspace, arquivadas inclusive.
    fn threads_of(&self, workspace: WorkspaceId) -> BTreeSet<ThreadId> {
        self.db
            .list_threads(workspace, true)
            .unwrap()
            .into_iter()
            .map(|thread| thread.id)
            .collect()
    }
}

fn paths(listed: &[ListedRepository]) -> Vec<PathBuf> {
    listed
        .iter()
        .map(|listed| listed.repository.path.clone())
        .collect()
}

fn rel(path: &str) -> PathBuf {
    Path::new(path).to_path_buf()
}

#[test]
fn opening_a_workspace_adopts_a_repository_that_had_its_own_workspace_with_checkouts_and_threads() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    git(
        &api,
        &[
            "worktree",
            "add",
            "-q",
            "../../api-feature",
            "-b",
            "feature",
        ],
    );
    let own = env.db.open_workspace(&api).unwrap();
    let feature = env.db.open_workspace(&env.path("api-feature")).unwrap();
    assert_eq!(feature.workspace.id, own.workspace.id);
    let repository = own.repositories[0].repository.id;
    let at_api = env.db.create_thread(own.checkout.id, Some("api")).unwrap();
    let at_feature = env
        .db
        .create_thread(feature.checkout.id, Some("feature"))
        .unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    let workspace = opened.workspace.id;
    assert_ne!(workspace, own.workspace.id);
    assert_eq!(paths(&opened.repositories), [rel("api")]);
    assert_eq!(opened.repositories[0].repository.id, repository);
    assert_eq!(opened.repositories[0].repository.workspace_id, workspace);
    assert_eq!(
        env.checkouts_of(workspace, repository),
        BTreeSet::from([own.checkout.id, feature.checkout.id])
    );
    assert_eq!(
        env.threads_of(workspace),
        BTreeSet::from([at_api.id, at_feature.id])
    );
    for (thread, checkout) in [
        (&at_api, own.checkout.id),
        (&at_feature, feature.checkout.id),
    ] {
        let moved = env.db.thread(thread.id).unwrap();
        assert_eq!(moved.workspace_id, workspace);
        assert_eq!(moved.checkout_id, checkout);
    }
    let direct = env.db.open_workspace(&api).unwrap();
    assert_eq!(direct.workspace.id, workspace);
    assert_eq!(direct.checkout.id, own.checkout.id);
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 3);
}

#[test]
fn a_repository_found_by_the_git_common_dir_of_a_worktree_inside_the_workspace_is_adopted() {
    let mut env = env();
    let root = env.folder("acme");
    let source = env.repo("fonte");
    let other = env.db.open_workspace(&source).unwrap();
    let thread = env.db.create_thread(other.checkout.id, None).unwrap();
    git(
        &source,
        &["worktree", "add", "-q", "../acme/fonte-wt", "-b", "wt"],
    );

    let opened = env.db.open_workspace(&root).unwrap();

    let workspace = opened.workspace.id;
    assert_eq!(paths(&opened.repositories), [rel("fonte-wt")]);
    let repository = opened.repositories[0].repository.id;
    assert_eq!(repository, other.repositories[0].repository.id);
    let checkouts = env.checkouts_of(workspace, repository);
    assert_eq!(checkouts.len(), 2);
    assert!(checkouts.contains(&other.checkout.id));
    assert_eq!(env.threads_of(workspace), BTreeSet::from([thread.id]));
    let direct = env.db.open_workspace(&source).unwrap();
    assert_eq!(direct.workspace.id, workspace);
    assert_eq!(
        direct.checkout.id, other.checkout.id,
        "o checkout fora do workspace continua reconhecido pelo marcador"
    );
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 3);
}
