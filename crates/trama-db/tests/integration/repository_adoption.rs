//! A adoção: abrir um workspace que contém um repositório de outro workspace traz o repositório,
//! com os checkouts e as threads; e abrir direto um repositório leva ao workspace dele.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use common::git;
use rusqlite::Connection;
use tempfile::TempDir;
use trama_core::{CheckoutId, RepositoryId, ThreadId, WorkspaceId};
use trama_db::{Db, DbError, ListedRepository, WorkspaceAvailability};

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

#[test]
fn the_old_workspace_left_empty_by_the_adoption_is_deleted() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let source = env.repo("fonte");
    let own = env.db.open_workspace(&api).unwrap();
    let other = env.db.open_workspace(&source).unwrap();
    git(
        &source,
        &["worktree", "add", "-q", "../acme/fonte-wt", "-b", "wt"],
    );

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(paths(&opened.repositories), [rel("api"), rel("fonte-wt")]);
    assert_eq!(env.db.list_workspaces().unwrap(), [opened.workspace]);
    for old in [own.workspace.id, other.workspace.id] {
        assert!(matches!(
            env.db.workspace(old),
            Err(DbError::NotFound {
                entity: "workspace",
                ..
            })
        ));
        assert!(env.db.checkouts(old).unwrap().is_empty());
        assert!(env.db.repositories(old).unwrap().is_empty());
    }
}

#[test]
fn a_repository_inside_the_root_of_another_workspace_stays_there_without_moving_back_and_forth() {
    let mut env = env();
    let root = env.folder("acme");
    let clientes = env.folder("acme/clientes");
    env.repo("acme/clientes/web");
    let group = env.db.open_workspace(&clientes).unwrap();
    let web = group.repositories[0].repository.id;
    let checkout = *env.checkouts_of(group.workspace.id, web).first().unwrap();
    let thread = env.db.create_thread(checkout, Some("web")).unwrap();

    let around = env.db.open_workspace(&root).unwrap();
    let inside = env.db.open_workspace(&clientes).unwrap();
    let around_again = env.db.open_workspace(&root).unwrap();

    assert!(
        around.repositories.is_empty(),
        "web é do workspace de dentro"
    );
    assert!(around_again.repositories.is_empty());
    assert_eq!(inside.workspace.id, group.workspace.id);
    assert_eq!(inside.repositories, group.repositories);
    assert_eq!(env.db.thread(thread.id).unwrap(), thread);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 2);
}

#[test]
fn adopting_the_root_of_the_old_workspace_brings_the_whole_old_workspace() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let core = env.repo("acme/api/libs/core");
    let own = env.db.open_workspace(&api).unwrap();
    assert_eq!(paths(&own.repositories), [rel(""), rel("libs/core")]);
    let core_repository = own.repositories[1].repository.id;
    let core_checkout = *env
        .checkouts_of(own.workspace.id, core_repository)
        .first()
        .unwrap();
    let thread = env.db.create_thread(core_checkout, Some("core")).unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    let workspace = opened.workspace.id;
    assert_eq!(paths(&opened.repositories), [rel("api")]);
    assert_eq!(
        opened.repositories[0].repository.id,
        own.repositories[0].repository.id
    );
    assert_eq!(env.db.list_workspaces().unwrap(), [opened.workspace]);
    // libs/core fica dentro de um repositório interno: não vira repositório do workspace que abre
    // (E38) e entra como checkout comum, com a thread (E40).
    let moved = env
        .db
        .checkouts(workspace)
        .unwrap()
        .into_iter()
        .find(|checkout| checkout.id == core_checkout)
        .expect("o checkout de libs/core vem junto");
    assert_eq!(moved.repository_id, None);
    let after = env.db.thread(thread.id).unwrap();
    assert_eq!(
        (after.workspace_id, after.checkout_id),
        (workspace, core_checkout)
    );
    let direct = env.db.open_workspace(&core).unwrap();
    assert_eq!(direct.workspace.id, workspace);
    assert_eq!(direct.checkout.id, core_checkout);
    assert_eq!(direct.checkout.repository_id, None);
    assert_eq!(paths(&direct.repositories), [rel("api")]);
}

#[test]
fn a_checkout_that_came_with_the_old_workspace_keeps_its_tree_apart_from_the_repository_around_it()
{
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    env.repo("acme/api/libs/core");
    fs::write(api.join("README.md"), "api\n").unwrap();
    fs::write(api.join("libs/core/lib.rs"), "// core\n").unwrap();
    let own = env.db.open_workspace(&api).unwrap();
    let core = *env
        .checkouts_of(own.workspace.id, own.repositories[1].repository.id)
        .first()
        .unwrap();
    let opened = env.db.open_workspace(&root).unwrap();

    let synced = env.db.sync_checkout(opened.checkout.id).unwrap();

    assert!(synced.warnings.is_empty(), "{:?}", synced.warnings);
    let tree_paths = |checkout| -> Vec<PathBuf> {
        let timeline = env.db.mounted_timeline(checkout).unwrap().unwrap();
        let files = env.db.timeline_files(timeline.id).unwrap();
        files.into_iter().map(|file| file.path).collect()
    };
    assert_eq!(
        tree_paths(own.checkout.id),
        [rel(".trama/.gitignore"), rel("README.md")]
    );
    assert_eq!(tree_paths(core), [rel(".trama/.gitignore"), rel("lib.rs")]);
}

#[test]
fn a_repository_that_is_not_the_root_of_its_workspace_stays_there_even_with_its_checkouts_outside()
{
    let mut env = env();
    let root = env.folder("acme");
    env.folder("grupo");
    let web = env.repo("grupo/web");
    let group = env.db.open_workspace(&env.path("grupo")).unwrap();
    let repository = group.repositories[0].clone();
    let checkout = *env
        .checkouts_of(group.workspace.id, repository.repository.id)
        .first()
        .unwrap();
    let thread = env.db.create_thread(checkout, Some("web")).unwrap();
    // A pasta do repositório sai da raiz do workspace e é aberta no lugar novo.
    let moved = root.join("web");
    fs::rename(&web, &moved).unwrap();
    assert_eq!(
        env.db.open_workspace(&moved).unwrap().workspace.id,
        group.workspace.id
    );

    let opened = env.db.open_workspace(&root).unwrap();

    assert!(opened.repositories.is_empty(), "web é de grupo (E39)");
    assert_eq!(
        env.checkouts_of(group.workspace.id, repository.repository.id),
        BTreeSet::from([checkout])
    );
    assert_eq!(env.db.thread(thread.id).unwrap(), thread);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 2);
}

#[test]
fn a_repository_of_a_workspace_without_a_root_checkout_stays_there() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let own = env.db.open_workspace(&api).unwrap();
    let thread = env.db.create_thread(own.checkout.id, Some("api")).unwrap();
    // Um workspace que ficou sem checkout da raiz, como os que a adoção sem a E40 deixava.
    Connection::open(env.dir.path().join("trama.db"))
        .unwrap()
        .execute(
            "UPDATE checkouts SET workspace_root = 0 WHERE workspace_id = ?1",
            [own.workspace.id.as_bytes()],
        )
        .unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    assert!(
        opened.repositories.is_empty(),
        "nada vai junto da raiz (E39)"
    );
    let kept: Vec<_> = env
        .db
        .repositories(own.workspace.id)
        .unwrap()
        .into_iter()
        .map(|listed| listed.repository)
        .collect();
    assert_eq!(kept, [own.repositories[0].repository.clone()]);
    assert_eq!(env.db.thread(thread.id).unwrap(), thread);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 2);
}

#[test]
fn the_mutation_version_of_each_moved_thread_goes_up() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let own = env.db.open_workspace(&api).unwrap();
    let first = env.db.create_thread(own.checkout.id, Some("um")).unwrap();
    let first = env
        .db
        .rename_thread(first.id, Some("um de novo"), first.mutation_version)
        .unwrap();
    let second = env.db.create_thread(own.checkout.id, Some("dois")).unwrap();

    env.db.open_workspace(&root).unwrap();

    for before in [first, second] {
        let after = env.db.thread(before.id).unwrap();
        assert_eq!(after.mutation_version, before.mutation_version.next());
        assert!(matches!(
            env.db
                .rename_thread(before.id, Some("velha"), before.mutation_version),
            Err(DbError::Conflict { .. })
        ));
    }
}

#[test]
fn the_adoption_is_atomic_and_a_failure_moving_one_thread_leaves_everything_where_it_was() {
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
    let at_api = env.db.create_thread(own.checkout.id, Some("api")).unwrap();
    let at_feature = env
        .db
        .create_thread(feature.checkout.id, Some("feature"))
        .unwrap();
    let checkouts = env.db.checkouts(own.workspace.id).unwrap();
    let raw = Connection::open(env.dir.path().join("trama.db")).unwrap();
    raw.execute_batch(
        "CREATE TRIGGER falha_ao_mover BEFORE UPDATE OF workspace_id ON threads
         WHEN OLD.title = 'feature'
         BEGIN SELECT RAISE(ABORT, 'falha simulada ao mover a thread'); END;",
    )
    .unwrap();

    let failed = env.db.open_workspace(&root);

    let error = failed.unwrap_err().to_string();
    assert!(error.contains("falha simulada"), "{error}");
    assert_eq!(env.db.checkouts(own.workspace.id).unwrap(), checkouts);
    assert_eq!(
        env.db.repositories(own.workspace.id).unwrap(),
        own.repositories
    );
    assert_eq!(env.db.thread(at_api.id).unwrap(), at_api);
    assert_eq!(env.db.thread(at_feature.id).unwrap(), at_feature);
    let WorkspaceAvailability::Open { workspace } = env.db.workspace_availability(&root).unwrap()
    else {
        panic!("a raiz já é um workspace");
    };
    assert!(env.db.repositories(workspace).unwrap().is_empty());
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 1);

    raw.execute_batch("DROP TRIGGER falha_ao_mover").unwrap();
    let opened = env.db.open_workspace(&root).unwrap();
    assert_eq!(opened.workspace.id, workspace);
    assert_eq!(
        env.threads_of(workspace),
        BTreeSet::from([at_api.id, at_feature.id])
    );
}

#[test]
fn an_adopted_checkout_keeps_its_mounted_timeline_and_its_files() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    fs::write(api.join("README.md"), "api\n").unwrap();
    let own = env.db.open_workspace(&api).unwrap();
    let synced = env.db.sync_checkout(own.checkout.id).unwrap();
    let files = env.db.timeline_files(synced.timeline.id).unwrap();

    env.db.open_workspace(&root).unwrap();

    assert_eq!(
        env.db.mounted_timeline(own.checkout.id).unwrap(),
        Some(synced.timeline.clone())
    );
    assert_eq!(env.db.timeline_files(synced.timeline.id).unwrap(), files);
    fs::write(api.join("NOTAS.md"), "depois\n").unwrap();
    let again = env.db.sync_checkout(own.checkout.id).unwrap();
    assert_eq!(again.timeline.id, synced.timeline.id);
    assert!(
        env.db
            .timeline_files(again.timeline.id)
            .unwrap()
            .iter()
            .any(|file| file.path == Path::new("NOTAS.md"))
    );
}

#[test]
fn the_checkouts_that_mount_the_tree_of_the_adopted_repository_come_along() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    fs::write(api.join("README.md"), "api\n").unwrap();
    let own = env.db.open_workspace(&api).unwrap();
    let main = env.db.sync_checkout(own.checkout.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    let mounted = env
        .db
        .mount_timeline(fork.id, &env.path("api-fork"))
        .unwrap();
    assert_eq!(mounted.workspace_id, own.workspace.id);
    let thread = env.db.create_thread(mounted.id, Some("fork")).unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    let workspace = opened.workspace.id;
    assert!(
        env.db
            .checkouts(workspace)
            .unwrap()
            .iter()
            .any(|checkout| checkout.id == mounted.id)
    );
    assert_eq!(env.db.thread(thread.id).unwrap().workspace_id, workspace);
    assert_eq!(
        env.db
            .mounted_timeline(mounted.id)
            .unwrap()
            .map(|timeline| timeline.id),
        Some(fork.id)
    );
    assert_eq!(env.db.list_workspaces().unwrap(), [opened.workspace]);
}

#[test]
fn the_checkout_that_mounts_a_tree_from_a_git_revision_of_the_adopted_repository_comes_along() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    fs::write(api.join("README.md"), "api\n").unwrap();
    git(&api, &["add", "README.md"]);
    git(&api, &["commit", "-q", "-m", "readme"]);
    let own = env.db.open_workspace(&api).unwrap();
    let revision = env
        .db
        .tree_from_git_revision(own.checkout.id, "HEAD")
        .unwrap();
    let mounted = env
        .db
        .mount_timeline(revision.id, &env.path("api-revisao"))
        .unwrap();
    assert_eq!(mounted.workspace_id, own.workspace.id);

    let opened = env.db.open_workspace(&root).unwrap();

    assert!(
        env.db
            .checkouts(opened.workspace.id)
            .unwrap()
            .iter()
            .any(|checkout| checkout.id == mounted.id)
    );
    assert_eq!(env.db.list_workspaces().unwrap(), [opened.workspace]);
}

#[test]
fn opening_directly_an_inner_repository_not_found_yet_opens_its_workspace_with_its_checkout() {
    let mut env = env();
    let root = env.folder("acme");
    let created = env.db.open_workspace(&root).unwrap();
    let workspace = created.workspace.id;
    let api = env.repo("acme/clientes/api");

    assert_eq!(
        env.db.workspace_availability(&api).unwrap(),
        WorkspaceAvailability::Open { workspace }
    );
    let opened = env.db.open_workspace(&api).unwrap();

    assert_eq!(opened.workspace.id, workspace);
    assert_eq!(opened.checkout.root, api);
    assert_eq!(paths(&opened.repositories), [rel("clientes/api")]);
    assert_eq!(
        opened.checkout.repository_id,
        Some(opened.repositories[0].repository.id)
    );
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 2);
    let again = env.db.open_workspace(&api).unwrap();
    assert_eq!(again.checkout.id, opened.checkout.id);
}

#[test]
fn opening_directly_a_git_folder_that_the_search_skips_opens_the_checkout_around_it() {
    let mut env = env();
    let source = env.repo("fonte");
    let root = env.repo("app");
    git(
        &root,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            source.to_str().unwrap(),
            "mods/clonado",
        ],
    );
    let core = env.repo("app/libs/core");
    let created = env.db.open_workspace(&root).unwrap();
    let workspace = created.workspace.id;
    let hidden = env.repo("app/.cache/ferramenta");
    let nested = env.repo("app/libs/core/vendor/dentro");
    let submodule = root.join("mods/clonado");

    for (dir, around) in [(&hidden, &root), (&nested, &core), (&submodule, &root)] {
        assert_eq!(
            env.db.workspace_availability(dir).unwrap(),
            WorkspaceAvailability::OpenEnclosing {
                workspace,
                checkout_root: around.clone(),
            },
            "{dir:?}"
        );
        let opened = env.db.open_workspace(dir).unwrap();
        assert_eq!(&opened.checkout.root, around, "{dir:?}");
        assert!(!dir.join(".trama").exists(), "{dir:?}");
    }
    assert_eq!(
        paths(&env.db.repositories(workspace).unwrap()),
        [rel(""), rel("libs/core")]
    );
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 2);
}

#[test]
fn opening_directly_a_worktree_of_an_inner_repository_opens_its_workspace_by_the_git_common_dir() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let created = env.db.open_workspace(&root).unwrap();
    let repository = created.repositories[0].repository.id;
    git(
        &api,
        &["worktree", "add", "-q", "../../api-hotfix", "-b", "hotfix"],
    );
    let hotfix = env.path("api-hotfix");

    assert_eq!(
        env.db.workspace_availability(&hotfix).unwrap(),
        WorkspaceAvailability::Open {
            workspace: created.workspace.id
        }
    );
    let opened = env.db.open_workspace(&hotfix).unwrap();

    assert_eq!(opened.workspace.id, created.workspace.id);
    assert_eq!(opened.checkout.root, hotfix);
    assert_eq!(opened.checkout.repository_id, Some(repository));
    assert_eq!(paths(&opened.repositories), [rel("api")]);
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
}

#[test]
fn a_repository_whose_path_is_taken_in_the_workspace_that_opens_stays_where_it_is() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let created = env.db.open_workspace(&root).unwrap();
    fs::remove_dir_all(&api).unwrap();
    let novo = env.repo("novo");
    let own = env.db.open_workspace(&novo).unwrap();
    fs::rename(&novo, &api).unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(opened.repositories, created.repositories);
    assert_eq!(
        env.db.repositories(own.workspace.id).unwrap()[0]
            .repository
            .id,
        own.repositories[0].repository.id
    );
    assert_eq!(
        env.db.checkouts(own.workspace.id).unwrap()[0].id,
        own.checkout.id
    );
    assert_eq!(env.db.list_workspaces().unwrap().len(), 2);
}
