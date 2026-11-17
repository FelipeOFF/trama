//! A busca dos repositórios internos de um workspace: as pastas com `.git` dentro dele, fora de
//! outro repositório interno, sem submódulos nem pastas ocultas, cada uma com o próprio checkout.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use common::git;
use tempfile::TempDir;
use trama_core::{Availability, Checkout, FixedClock, Identity, RepositoryId, WorkspaceId};
use trama_db::{Db, DbError, ListedRepository, OpenWarning, WorkspaceAvailability};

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
    /// Uma pasta nova, pelo caminho canônico.
    fn folder(&self, name: &str) -> PathBuf {
        let path = self.dir.path().join(name);
        fs::create_dir_all(&path).unwrap();
        fs::canonicalize(path).unwrap()
    }

    /// Um repositório git novo, com um commit.
    fn repo(&self, name: &str) -> PathBuf {
        let repo = self.folder(name);
        git(&repo, &["init", "-q"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "inicio"]);
        repo
    }

    fn paths(&self, workspace: WorkspaceId) -> Vec<PathBuf> {
        paths(&self.db.repositories(workspace).unwrap())
    }

    /// Os checkouts do repositório.
    fn checkouts_of(&self, workspace: WorkspaceId, repository: RepositoryId) -> Vec<Checkout> {
        self.db
            .checkouts(workspace)
            .unwrap()
            .into_iter()
            .filter(|checkout| checkout.repository_id == Some(repository))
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
fn every_folder_with_dot_git_in_a_folder_without_git_is_a_repository_at_any_depth() {
    let mut env = env();
    let root = env.folder("acme");
    env.repo("acme/api");
    env.repo("acme/clientes/web");
    env.repo("acme/clientes/legado/mobile");
    env.folder("acme/docs/notas");

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(
        paths(&opened.repositories),
        [
            rel("api"),
            rel("clientes/legado/mobile"),
            rel("clientes/web")
        ]
    );
    assert!(
        opened
            .repositories
            .iter()
            .all(|listed| listed.availability == Availability::Available)
    );
    assert_eq!(opened.checkout.root, root);
    assert_eq!(opened.checkout.repository_id, None, "a raiz não tem git");
    assert_eq!(env.paths(opened.workspace.id), paths(&opened.repositories));
}

#[test]
fn a_root_with_git_is_a_repository_and_the_repositories_inside_it_are_too() {
    let mut env = env();
    let root = env.repo("app");
    env.repo("app/libs/core");
    env.repo("app/libs/core/vendor/dentro");
    env.repo("app/ferramentas/cli");

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(
        paths(&opened.repositories),
        [rel(""), rel("ferramentas/cli"), rel("libs/core")],
        "um repositório dentro de um repositório interno não conta"
    );
    assert_eq!(
        opened.checkout.repository_id,
        Some(opened.repositories[0].repository.id)
    );
}

/// Adiciona em `repo`, no caminho `path`, um submódulo clonado de `source`.
fn add_submodule(repo: &Path, source: &Path, path: &str) {
    git(
        repo,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            source.to_str().unwrap(),
            path,
        ],
    );
}

#[test]
fn submodules_of_the_root_repository_are_never_repositories_of_the_workspace() {
    let mut env = env();
    let source = env.repo("fonte");
    let root = env.repo("app");
    add_submodule(&root, &source, "mods/clonado");
    assert!(root.join("mods/clonado/.git").is_file());
    // Um repositório que já existia na pasta entra como submódulo com a própria pasta `.git`.
    env.repo("app/mods/existente");
    add_submodule(
        &root,
        &env.dir.path().join("app/mods/existente"),
        "mods/existente",
    );
    assert!(root.join("mods/existente/.git").is_dir());
    // Um submódulo que saiu do `.gitmodules`, como numa branch que não o declara, ainda tem o
    // git dir dentro de `.git/modules`.
    add_submodule(&root, &source, "mods/orfao");
    git(
        &root,
        &[
            "config",
            "-f",
            ".gitmodules",
            "--remove-section",
            "submodule.mods/orfao",
        ],
    );
    assert!(root.join("mods/orfao/.git").is_file());
    env.repo("app/libs/core");

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(paths(&opened.repositories), [rel(""), rel("libs/core")]);
}

#[test]
fn submodules_of_an_inner_repository_are_not_repositories_of_the_workspace() {
    let mut env = env();
    let source = env.repo("fonte");
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    add_submodule(&api, &source, "mods/clonado");

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(paths(&opened.repositories), [rel("api")]);
}

#[test]
fn the_search_skips_hidden_folders_at_any_depth() {
    let mut env = env();
    let root = env.folder("acme");
    env.repo("acme/.cache/ferramenta");
    env.repo("acme/clientes/.antigo/web");
    env.repo("acme/clientes/web");

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(paths(&opened.repositories), [rel("clientes/web")]);
}

#[test]
fn each_repository_found_gets_its_own_checkout_that_recognizes_its_folder() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let web = env.repo("acme/clientes/web");

    let opened = env.db.open_workspace(&root).unwrap();

    let workspace = opened.workspace.id;
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 3);
    for (listed, folder) in opened.repositories.iter().zip([&api, &web]) {
        let checkouts = env.checkouts_of(workspace, listed.repository.id);
        assert_eq!(checkouts.len(), 1);
        assert_eq!(&checkouts[0].root, folder);
        assert_eq!(
            env.db.workspace_availability(folder).unwrap(),
            WorkspaceAvailability::Open { workspace }
        );
        let direct = env.db.open_workspace(folder).unwrap();
        assert_eq!(direct.workspace.id, workspace);
        assert_eq!(direct.checkout.id, checkouts[0].id);
    }
    assert_eq!(env.db.list_workspaces().unwrap().len(), 1);
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 3);
}

#[test]
fn moving_an_inner_repository_and_opening_the_workspace_again_keeps_its_identity() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let first = env.db.open_workspace(&root).unwrap();
    let workspace = first.workspace.id;
    let repository = first.repositories[0].repository.id;
    let checkout = env.checkouts_of(workspace, repository)[0].id;
    let thread = env.db.create_thread(checkout, Some("api")).unwrap();
    env.folder("acme/servicos");
    let moved = root.join("servicos/api");
    fs::rename(&api, &moved).unwrap();

    let again = env.db.open_workspace(&root).unwrap();

    assert_eq!(again.repositories.len(), 1);
    assert_eq!(again.repositories[0].repository.id, repository);
    assert_eq!(again.repositories[0].repository.path, rel("servicos/api"));
    assert_eq!(again.repositories[0].availability, Availability::Available);
    let checkouts = env.checkouts_of(workspace, repository);
    assert_eq!(checkouts.len(), 1);
    assert_eq!(checkouts[0].id, checkout);
    assert_eq!(checkouts[0].root, moved);
    assert_eq!(env.db.thread(thread.id).unwrap().checkout_id, checkout);
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 2);
}

#[test]
fn moving_the_whole_workspace_keeps_its_inner_repositories() {
    let mut env = env();
    let root = env.folder("acme");
    env.repo("acme/api");
    let first = env.db.open_workspace(&root).unwrap();
    let moved = env.dir.path().join("acme-movido");
    fs::rename(&root, &moved).unwrap();
    let moved = fs::canonicalize(moved).unwrap();

    let again = env.db.open_workspace(&moved).unwrap();

    assert_eq!(again.workspace.id, first.workspace.id);
    assert_eq!(again.repositories.len(), 1);
    assert_eq!(
        again.repositories[0].repository.id,
        first.repositories[0].repository.id
    );
    assert_eq!(again.repositories[0].repository.path, rel("api"));
    assert_eq!(again.repositories[0].availability, Availability::Available);
    let checkouts = env.checkouts_of(again.workspace.id, again.repositories[0].repository.id);
    assert_eq!(checkouts.len(), 1);
    assert_eq!(checkouts[0].root, moved.join("api"));
}

#[test]
fn a_repository_cloned_later_appears_on_the_explicit_search_and_on_the_next_open() {
    let mut env = env();
    let source = env.repo("fonte");
    let root = env.folder("acme");
    env.repo("acme/api");
    let opened = env.db.open_workspace(&root).unwrap();
    let workspace = opened.workspace.id;
    git(&root, &["clone", "-q", source.to_str().unwrap(), "novo"]);

    let searched = env.db.search_repositories(workspace).unwrap();

    assert_eq!(paths(&searched.repositories), [rel("api"), rel("novo")]);
    assert!(
        searched
            .repositories
            .iter()
            .all(|listed| listed.availability == Availability::Available)
    );
    assert!(searched.warnings.is_empty());
    assert_eq!(
        searched.repositories,
        env.db.repositories(workspace).unwrap()
    );
    let novo = searched.repositories[1].repository.id;
    assert_eq!(env.checkouts_of(workspace, novo)[0].root, root.join("novo"));

    git(
        &root,
        &["clone", "-q", source.to_str().unwrap(), "grupo/outro"],
    );
    let again = env.db.open_workspace(&root).unwrap();

    assert_eq!(
        paths(&again.repositories),
        [rel("api"), rel("grupo/outro"), rel("novo")]
    );
    assert_eq!(again.repositories[2].repository.id, novo);
    assert_eq!(
        env.db.search_repositories(workspace).unwrap().repositories,
        again.repositories,
        "buscar de novo não muda nada"
    );
    assert_eq!(env.db.checkouts(workspace).unwrap().len(), 4);
}

#[test]
fn searching_an_unknown_workspace_is_refused() {
    let mut env = env();
    let error = env.db.search_repositories(WorkspaceId::new()).unwrap_err();
    assert!(matches!(
        error,
        DbError::NotFound {
            entity: "workspace",
            ..
        }
    ));
}

#[test]
fn a_repository_whose_folder_is_gone_is_unavailable_and_its_threads_stay_visible() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    env.repo("acme/web");
    let opened = env.db.open_workspace(&root).unwrap();
    let workspace = opened.workspace.id;
    let checkout = env.checkouts_of(workspace, opened.repositories[0].repository.id)[0].id;
    let thread = env.db.create_thread(checkout, Some("api")).unwrap();
    fs::remove_dir_all(&api).unwrap();

    let searched = env.db.search_repositories(workspace).unwrap();

    assert_eq!(paths(&searched.repositories), [rel("api"), rel("web")]);
    let availability: Vec<_> = searched
        .repositories
        .iter()
        .map(|listed| listed.availability)
        .collect();
    assert_eq!(
        availability,
        [Availability::Unavailable, Availability::Available]
    );
    assert_eq!(
        env.db.checkout_availability(checkout).unwrap(),
        Availability::Unavailable
    );
    assert_eq!(env.db.list_threads(workspace, false).unwrap(), [thread]);
    let again = env.db.open_workspace(&root).unwrap();
    assert_eq!(again.repositories, searched.repositories);
}

#[test]
fn the_repositories_found_and_their_checkouts_survive_reopening_the_database() {
    let mut env = env();
    let root = env.folder("acme");
    env.repo("acme/api");
    env.repo("acme/clientes/web");
    let opened = env.db.open_workspace(&root).unwrap();
    let checkouts = env.db.checkouts(opened.workspace.id).unwrap();

    drop(env.db);
    let mut db = Db::open(&env.dir.path().join("trama.db"), env.clock.clone()).unwrap();

    assert_eq!(
        db.repositories(opened.workspace.id).unwrap(),
        opened.repositories
    );
    assert_eq!(db.checkouts(opened.workspace.id).unwrap(), checkouts);
    let again = db.open_workspace(&root).unwrap();
    assert_eq!(again.repositories, opened.repositories);
    assert_eq!(db.checkouts(opened.workspace.id).unwrap().len(), 3);
}

#[test]
fn a_thread_in_the_root_checkout_sees_the_whole_workspace_and_one_in_a_repository_sees_only_it() {
    let mut env = env();
    let root = env.repo("app");
    let core = env.repo("app/libs/core");
    env.repo("app/libs/ui");
    let opened = env.db.open_workspace(&root).unwrap();
    let workspace = opened.workspace.id;
    let at_root = env.db.create_thread(opened.checkout.id, None).unwrap();
    let core_repository = opened.repositories[1].repository.id;
    let core_checkout = env.checkouts_of(workspace, core_repository)[0].id;
    let in_core = env.db.create_thread(core_checkout, None).unwrap();

    let whole = env.db.thread_scope(at_root.id).unwrap();
    let only = env.db.thread_scope(in_core.id).unwrap();

    assert_eq!(whole.root, root);
    assert_eq!(whole.repositories, opened.repositories);
    assert_eq!(
        paths(&whole.repositories),
        [rel(""), rel("libs/core"), rel("libs/ui")]
    );
    assert_eq!(only.root, core);
    assert_eq!(paths(&only.repositories), [rel("libs/core")]);
    assert_eq!(only.repositories[0].repository.id, core_repository);
}

#[test]
fn a_linked_worktree_inside_the_workspace_is_a_checkout_of_the_same_repository() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    git(
        &api,
        &["worktree", "add", "-q", "../a-feature", "-b", "feature"],
    );

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(
        paths(&opened.repositories),
        [rel("api")],
        "o repositório fica na pasta com o .git, mesmo com o worktree antes dela"
    );
    let roots: Vec<_> = env
        .checkouts_of(opened.workspace.id, opened.repositories[0].repository.id)
        .into_iter()
        .map(|checkout| checkout.root)
        .collect();
    assert_eq!(roots.len(), 2);
    assert!(roots.contains(&api) && roots.contains(&root.join("a-feature")));
}

#[cfg(unix)]
#[test]
fn a_repository_folder_without_write_access_is_identified_by_its_path_with_a_warning() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    fs::set_permissions(&api, fs::Permissions::from_mode(0o555)).unwrap();

    let first = env.db.open_workspace(&root);
    let again = env
        .db
        .search_repositories(first.as_ref().unwrap().workspace.id);
    fs::set_permissions(&api, fs::Permissions::from_mode(0o755)).unwrap();
    let (first, again) = (first.unwrap(), again.unwrap());

    for warnings in [&first.warnings, &again.warnings] {
        assert!(
            matches!(&warnings[..], [OpenWarning::MarkerNotWritten { dir, .. }] if dir == &api),
            "{warnings:?}"
        );
    }
    assert_eq!(again.repositories, first.repositories);
    let checkouts = env.checkouts_of(first.workspace.id, first.repositories[0].repository.id);
    assert_eq!(
        checkouts.len(),
        1,
        "a busca de novo reconhece a pasta pelo caminho"
    );
    assert_eq!(checkouts[0].identity, Identity::PathFallback);
    assert_eq!(checkouts[0].root, api);
}

#[test]
fn a_repository_that_belongs_to_another_workspace_stays_there() {
    let mut env = env();
    let root = env.folder("acme");
    let api = env.repo("acme/api");
    let own = env.db.open_workspace(&api).unwrap();
    let source = env.repo("fonte");
    let other = env.db.open_workspace(&source).unwrap();
    git(
        &source,
        &["worktree", "add", "-q", "../acme/fonte-wt", "-b", "wt"],
    );

    let opened = env.db.open_workspace(&root).unwrap();

    assert!(opened.repositories.is_empty());
    assert_eq!(env.db.checkouts(opened.workspace.id).unwrap().len(), 1);
    assert_eq!(
        env.db.checkouts(own.workspace.id).unwrap(),
        std::slice::from_ref(&own.checkout)
    );
    assert_eq!(
        env.db.checkouts(other.workspace.id).unwrap(),
        [other.checkout]
    );
    assert_eq!(
        env.db.repositories(own.workspace.id).unwrap(),
        own.repositories
    );
    assert_eq!(env.db.list_workspaces().unwrap().len(), 3);
    let direct = env.db.open_workspace(&api).unwrap();
    assert_eq!(direct.workspace.id, own.workspace.id);
    assert_eq!(direct.checkout.id, own.checkout.id);
}

#[cfg(unix)]
#[test]
fn the_search_does_not_follow_symbolic_links() {
    let mut env = env();
    let outside = env.repo("fora");
    let root = env.folder("acme");
    env.repo("acme/api");
    std::os::unix::fs::symlink(&outside, root.join("atalho")).unwrap();
    std::os::unix::fs::symlink(&root, root.join("volta")).unwrap();

    let opened = env.db.open_workspace(&root).unwrap();

    assert_eq!(paths(&opened.repositories), [rel("api")]);
}
