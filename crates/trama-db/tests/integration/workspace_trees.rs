//! Árvores num workspace com repositórios internos: a árvore do checkout da raiz deixa de fora as
//! pastas dos repositórios, cada checkout de repositório tem a própria árvore, e o sync da raiz
//! roda também o sync dos checkouts dos repositórios.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::git;
use tempfile::TempDir;
use trama_core::{Checkout, FixedClock};
use trama_db::{Db, FileContent, Opened, SyncWarning, TimelineFile};

struct Env {
    _dir: TempDir,
    _clock: Arc<FixedClock>,
    db: Db,
    /// A raiz do workspace, pelo caminho canônico.
    root: PathBuf,
}

/// Uma pasta `acme` vazia, ainda não aberta como workspace.
fn env() -> Env {
    let (dir, clock, db) = common::temp_db();
    let root = dir.path().join("acme");
    fs::create_dir(&root).unwrap();
    let root = fs::canonicalize(root).unwrap();
    Env {
        _dir: dir,
        _clock: clock,
        db,
        root,
    }
}

impl Env {
    /// Um repositório git novo em `path`, relativo à raiz.
    fn repo(&self, path: &str) {
        let repo = self.root.join(path);
        fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q"]);
    }

    fn write(&self, path: &str, body: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, body).unwrap();
    }

    fn open(&mut self) -> Opened {
        self.db.open_workspace(&self.root).unwrap()
    }

    /// O checkout com raiz em `path`, relativo à raiz do workspace.
    fn checkout(&self, opened: &Opened, path: &str) -> Checkout {
        let root = self.root.join(path);
        self.db
            .checkouts(opened.workspace.id)
            .unwrap()
            .into_iter()
            .find(|checkout| checkout.root == root)
            .unwrap_or_else(|| panic!("{path} não é um checkout do workspace"))
    }

    /// Os caminhos da linha do tempo montada no checkout.
    fn tree_paths(&self, checkout: &Checkout) -> Vec<String> {
        let timeline = self
            .db
            .mounted_timeline(checkout.id)
            .unwrap()
            .expect("o checkout monta uma linha do tempo");
        paths(&self.db.timeline_files(timeline.id).unwrap())
    }
}

fn paths(files: &[TimelineFile]) -> Vec<String> {
    files
        .iter()
        .map(|file| file.path.to_str().unwrap().to_owned())
        .collect()
}

#[test]
fn the_tree_of_the_root_checkout_leaves_out_the_folders_of_the_repositories() {
    let mut env = env();
    env.repo("api");
    env.repo("clientes/web");
    env.write("README.md", "acme\n");
    env.write("clientes/notas.md", "notas\n");
    env.write("api/main.rs", "fn main() {}\n");
    env.write("clientes/web/index.html", "<p>web</p>\n");
    let opened = env.open();

    env.db.sync_checkout(opened.checkout.id).unwrap();

    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".trama/.gitignore", "README.md", "clientes/notas.md"]
    );
}

#[test]
fn the_tree_of_a_root_with_git_also_leaves_out_the_folders_of_the_repositories_inside_it() {
    let mut env = env();
    env.repo("");
    env.repo("libs/core");
    env.write("README.md", "acme\n");
    env.write("libs/LEIA.md", "libs\n");
    env.write("libs/core/lib.rs", "// core\n");
    let opened = env.open();
    assert!(
        opened.checkout.repository_id.is_some(),
        "a raiz é um repositório"
    );

    env.db.sync_checkout(opened.checkout.id).unwrap();

    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".trama/.gitignore", "README.md", "libs/LEIA.md"]
    );
}

#[test]
fn each_repository_checkout_has_its_own_tree_following_its_own_gitignore() {
    let mut env = env();
    env.repo("api");
    env.write(".gitignore", "*.log\n");
    env.write("erro.log", "erro\n");
    env.write("dist/fica.txt", "a raiz não ignora dist\n");
    env.write("api/.gitignore", "dist/\n");
    env.write(
        "api/debug.log",
        "o .gitignore da raiz não vale no repositório\n",
    );
    env.write("api/dist/app.js", "// gerado\n");
    env.write("api/main.rs", "fn main() {}\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");

    let root = env.db.sync_checkout(opened.checkout.id).unwrap();
    let repository = env.db.sync_checkout(api.id).unwrap();

    assert_ne!(repository.timeline.tree_id, root.timeline.tree_id);
    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".gitignore", ".trama/.gitignore", "dist/fica.txt"]
    );
    assert_eq!(
        env.tree_paths(&api),
        [".gitignore", ".trama/.gitignore", "debug.log", "main.rs"]
    );
}

#[test]
fn the_sync_of_the_root_also_syncs_the_repositories_and_an_edit_from_the_root_reaches_their_tree() {
    let mut env = env();
    env.repo("api");
    env.repo("clientes/web");
    env.write("api/main.rs", "fn main() {}\n");
    env.write("clientes/web/index.html", "<p>web</p>\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");
    let web = env.checkout(&opened, "clientes/web");

    env.db.sync_checkout(opened.checkout.id).unwrap();
    assert_eq!(env.tree_paths(&api), [".trama/.gitignore", "main.rs"]);
    assert_eq!(env.tree_paths(&web), [".trama/.gitignore", "index.html"]);

    // Uma thread na raiz edita o repositório pelo caminho dele dentro da raiz.
    env.write("api/main.rs", "fn main() { println!(\"oi\"); }\n");
    env.write("api/src/lib.rs", "// lib\n");
    let synced = env.db.sync_checkout(opened.checkout.id).unwrap();

    assert!(synced.warnings.is_empty(), "{:?}", synced.warnings);
    let timeline = env.db.mounted_timeline(api.id).unwrap().unwrap();
    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(
        paths(&files),
        [".trama/.gitignore", "main.rs", "src/lib.rs"]
    );
    assert_eq!(
        files[1].content,
        FileContent::Text("fn main() { println!(\"oi\"); }\n".to_owned())
    );
    assert_eq!(env.tree_paths(&opened.checkout), [".trama/.gitignore"]);
}

#[test]
fn a_repository_whose_folder_is_gone_is_skipped_with_a_warning_and_the_rest_of_the_sync_goes_on() {
    let mut env = env();
    env.repo("api");
    env.repo("web");
    env.write("README.md", "acme\n");
    env.write("api/main.rs", "fn main() {}\n");
    env.write("web/index.html", "<p>web</p>\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");
    let web = env.checkout(&opened, "web");
    env.db.sync_checkout(opened.checkout.id).unwrap();
    let api_before = env.tree_paths(&api);

    fs::remove_dir_all(env.root.join("api")).unwrap();
    env.write("README.md", "acme, sem api\n");
    env.write("web/app.js", "// app\n");
    let synced = env.db.sync_checkout(opened.checkout.id).unwrap();

    assert!(
        matches!(
            synced.warnings.as_slice(),
            [SyncWarning::RepositorySkipped { checkout, reason }]
                if *checkout == api.id && !reason.is_empty()
        ),
        "{:?}",
        synced.warnings
    );
    assert_eq!(env.tree_paths(&api), api_before);
    assert_eq!(
        env.tree_paths(&web),
        [".trama/.gitignore", "app.js", "index.html"]
    );
    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(paths(&files), [".trama/.gitignore", "README.md"]);
    assert_eq!(
        files[1].content,
        FileContent::Text("acme, sem api\n".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn a_repository_whose_disk_cannot_be_read_is_skipped_with_a_warning_and_records_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = env();
    env.repo("api");
    env.repo("web");
    env.write("api/main.rs", "fn main() {}\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");
    let web = env.checkout(&opened, "web");
    env.db.sync_checkout(opened.checkout.id).unwrap();
    let api_before = env.tree_paths(&api);

    env.write("api/novo.rs", "// novo\n");
    env.write("api/trancado.rs", "// segredo\n");
    env.write("web/index.html", "<p>web</p>\n");
    env.write("README.md", "acme\n");
    let locked = env.root.join("api/trancado.rs");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let synced = env.db.sync_checkout(opened.checkout.id);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();
    let synced = synced.unwrap();

    assert!(
        matches!(
            synced.warnings.as_slice(),
            [SyncWarning::RepositorySkipped { checkout, reason }]
                if *checkout == api.id && !reason.is_empty()
        ),
        "{:?}",
        synced.warnings
    );
    assert_eq!(env.tree_paths(&api), api_before);
    assert_eq!(env.tree_paths(&web), [".trama/.gitignore", "index.html"]);
    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".trama/.gitignore", "README.md"]
    );
    env.db.sync_checkout(opened.checkout.id).unwrap();
    assert_eq!(
        env.tree_paths(&api),
        [".trama/.gitignore", "main.rs", "novo.rs", "trancado.rs"]
    );
}

#[cfg(unix)]
#[test]
fn a_repository_without_write_permission_is_imported_and_the_root_sync_says_which_one() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = env();
    env.repo("api");
    env.write("api/main.rs", "fn main() {}\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");
    let folder = env.root.join("api");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();

    let synced = env.db.sync_checkout(opened.checkout.id);
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    let synced = synced.unwrap();

    assert!(
        matches!(
            synced.warnings.as_slice(),
            [SyncWarning::RepositoryNotWritable { checkout, reason }]
                if *checkout == api.id && !reason.is_empty()
        ),
        "{:?}",
        synced.warnings
    );
    assert_eq!(env.tree_paths(&api), [".trama/.gitignore", "main.rs"]);
}

#[test]
fn a_repository_found_after_the_root_has_a_tree_leaves_the_root_tree_for_its_own() {
    let mut env = env();
    env.write("README.md", "acme\n");
    env.write("api/main.rs", "fn main() {}\n");
    let opened = env.open();
    env.db.sync_checkout(opened.checkout.id).unwrap();
    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".trama/.gitignore", "README.md", "api/main.rs"]
    );

    env.repo("api");
    env.db.search_repositories(opened.workspace.id).unwrap();
    let api = env.checkout(&opened, "api");
    env.db.sync_checkout(opened.checkout.id).unwrap();

    assert_eq!(
        env.tree_paths(&opened.checkout),
        [".trama/.gitignore", "README.md"]
    );
    assert_eq!(env.tree_paths(&api), [".trama/.gitignore", "main.rs"]);
}

#[test]
fn a_file_of_the_root_timeline_inside_the_folder_of_a_repository_is_not_written_there() {
    use trama_db::{MergeWarning, PostponeReason};

    let mut env = env();
    env.repo("api");
    env.write("README.md", "acme\n");
    env.write("api/main.rs", "fn main() {}\n");
    let opened = env.open();
    let api = env.checkout(&opened, "api");
    let main = env.db.sync_checkout(opened.checkout.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    // Montada fora da raiz, a linha do tempo não tem o repositório: lá `api` é uma pasta comum.
    let elsewhere = env.root.parent().unwrap().join("acme-fork");
    let agent = env.db.mount_timeline(fork.id, &elsewhere).unwrap();
    fs::create_dir_all(agent.root.join("api")).unwrap();
    fs::write(agent.root.join("api/intruso.rs"), "// da raiz\n").unwrap();

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    let excluded = PostponeReason::Excluded {
        within: "api".to_owned(),
    };
    assert_eq!(
        merged.warnings,
        [MergeWarning::Postponed {
            checkout: opened.checkout.id,
            path: PathBuf::from("api/intruso.rs"),
            reason: excluded.clone(),
        }]
    );
    assert!(!env.root.join("api/intruso.rs").exists());
    let synced = env.db.sync_checkout(opened.checkout.id).unwrap();
    assert_eq!(
        synced.warnings,
        [SyncWarning::Postponed {
            checkout: opened.checkout.id,
            path: PathBuf::from("api/intruso.rs"),
            reason: excluded,
        }]
    );
    assert_eq!(env.tree_paths(&api), [".trama/.gitignore", "main.rs"]);
}

/// O cenário da E39: `acme/clientes` é um workspace com o repositório `web`, aberto antes de `acme`,
/// que não o adota. Devolve `acme` e `acme/clientes` abertos.
fn with_workspace_inside(env: &mut Env) -> (Opened, Opened) {
    env.repo("clientes/web");
    env.write("README.md", "acme\n");
    env.write("clientes/notas.md", "notas\n");
    env.write("clientes/web/index.html", "<p>web</p>\n");
    let clientes = env.db.open_workspace(&env.root.join("clientes")).unwrap();
    let acme = env.open();
    assert!(acme.repositories.is_empty(), "web fica em clientes (E39)");
    (acme, clientes)
}

#[test]
fn the_tree_of_a_checkout_leaves_out_a_folder_that_is_a_checkout_of_another_workspace() {
    let mut env = env();
    let (acme, clientes) = with_workspace_inside(&mut env);
    let web = env.checkout(&clientes, "clientes/web");

    let synced = env.db.sync_checkout(acme.checkout.id).unwrap();

    assert!(synced.warnings.is_empty(), "{:?}", synced.warnings);
    assert_eq!(
        env.tree_paths(&acme.checkout),
        [".trama/.gitignore", "README.md"]
    );
    assert!(
        env.db.mounted_timeline(web.id).unwrap().is_none(),
        "o sync de acme não roda o de outro workspace"
    );
    env.db.sync_checkout(clientes.checkout.id).unwrap();
    assert_eq!(
        env.tree_paths(&clientes.checkout),
        [".trama/.gitignore", "notas.md"]
    );
    assert_eq!(env.tree_paths(&web), [".trama/.gitignore", "index.html"]);
}

#[test]
fn a_file_of_the_timeline_inside_a_checkout_of_another_workspace_is_not_written_there() {
    use trama_db::{MergeWarning, PostponeReason};

    let mut env = env();
    let (acme, clientes) = with_workspace_inside(&mut env);
    let web = env.checkout(&clientes, "clientes/web");
    env.db.sync_checkout(clientes.checkout.id).unwrap();
    let web_before = env.tree_paths(&web);
    let main = env.db.sync_checkout(acme.checkout.id).unwrap().timeline;
    let fork = env.db.fork_timeline(main.id).unwrap();
    // Montada fora de acme, a linha do tempo não tem o outro workspace: lá `clientes` é uma pasta
    // comum.
    let elsewhere = env.root.parent().unwrap().join("acme-fork");
    let agent = env.db.mount_timeline(fork.id, &elsewhere).unwrap();
    fs::create_dir_all(agent.root.join("clientes/web")).unwrap();
    fs::write(
        agent.root.join("clientes/web/intruso.html"),
        "<p>de acme</p>\n",
    )
    .unwrap();

    let merged = env.db.merge_timeline(fork.id, main.id).unwrap();

    let excluded = PostponeReason::Excluded {
        within: "clientes".to_owned(),
    };
    assert_eq!(
        merged.warnings,
        [MergeWarning::Postponed {
            checkout: acme.checkout.id,
            path: PathBuf::from("clientes/web/intruso.html"),
            reason: excluded.clone(),
        }]
    );
    assert!(!env.root.join("clientes/web/intruso.html").exists());
    let synced = env.db.sync_checkout(acme.checkout.id).unwrap();
    assert_eq!(
        synced.warnings,
        [SyncWarning::Postponed {
            checkout: acme.checkout.id,
            path: PathBuf::from("clientes/web/intruso.html"),
            reason: excluded,
        }]
    );
    env.db.sync_checkout(clientes.checkout.id).unwrap();
    assert_eq!(env.tree_paths(&web), web_before);
}
