//! Árvore a partir de uma revisão git: os arquivos da revisão entram numa árvore nova, que guarda
//! a revisão base, sem que o git rode hooks ou peça nada no terminal.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::CheckoutId;
use trama_db::{DbError, FileContent, TimelineFile};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Um workspace cuja raiz é um repositório git, e o checkout dela.
fn repository() -> (common::Env, CheckoutId, PathBuf) {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    common::git(&root, &["init", "-q"]);
    let checkout = env.db.open_dir(&root).unwrap().checkout.id;
    (env, checkout, root)
}

/// Grava um commit com os caminhos dados e devolve o id completo dele.
fn commit(root: &Path, paths: &[&str], message: &str) -> String {
    let mut add = vec!["add", "--"];
    add.extend_from_slice(paths);
    common::git(root, &add);
    common::git(root, &["commit", "-q", "--no-verify", "-m", message]);
    common::git(root, &["rev-parse", "HEAD"]).trim().to_owned()
}

fn content<'a>(files: &'a [TimelineFile], path: &str) -> &'a FileContent {
    &files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} não está na linha do tempo"))
        .content
}

fn paths(files: &[TimelineFile]) -> Vec<&str> {
    files
        .iter()
        .map(|file| file.path.to_str().unwrap())
        .collect()
}

#[test]
fn a_tree_from_a_git_revision_has_the_files_of_that_revision_and_not_those_of_the_disk() {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    write(&root, "src/main.rs", "fn main() {}\n");
    let first = commit(&root, &["README.md", "src/main.rs"], "primeiro");
    write(&root, "README.md", "versão 2\n");
    write(&root, "novo.txt", "novo\n");
    commit(&root, &["README.md", "novo.txt"], "segundo");
    write(&root, "README.md", "editado no disco\n");

    let timeline = env.db.tree_from_git_revision(checkout, &first).unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(paths(&files), ["README.md", "src/main.rs"]);
    assert_eq!(
        content(&files, "README.md"),
        &FileContent::Text("versão 1\n".to_owned())
    );
    assert_eq!(
        content(&files, "src/main.rs"),
        &FileContent::Text("fn main() {}\n".to_owned())
    );
}

fn executable(files: &[TimelineFile], path: &str) -> bool {
    files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} não está na linha do tempo"))
        .executable
}

#[cfg(unix)]
#[test]
fn the_files_of_the_revision_keep_the_executable_bit_links_and_binaries_and_leave_submodules_out() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (mut env, checkout, root) = repository();
    write(&root, "run.sh", "#!/bin/sh\n");
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    write(&root, "notas.txt", "notas\n");
    write(&root, "imagem.bin", [0xff, 0x00, 0x10, 0x80]);
    write(&root, "grande.txt", "a".repeat(1024 * 1024 + 1));
    symlink("notas.txt", root.join("link")).unwrap();
    let paths_in_commit = ["run.sh", "notas.txt", "imagem.bin", "grande.txt", "link"];
    let first = commit(&root, &paths_in_commit, "arquivos");
    // Um submódulo é um commit de outro repositório: fica fora da árvore.
    let gitlink = format!("160000,{first},vendor/lib");
    common::git(&root, &["update-index", "--add", "--cacheinfo", &gitlink]);
    let revision = commit(&root, &[], "submódulo");

    let timeline = env.db.tree_from_git_revision(checkout, &revision).unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(
        paths(&files),
        ["grande.txt", "imagem.bin", "link", "notas.txt", "run.sh"]
    );
    assert!(executable(&files, "run.sh"));
    assert!(!executable(&files, "notas.txt"));
    assert!(!executable(&files, "link"));
    assert_eq!(
        content(&files, "link"),
        &FileContent::Link(PathBuf::from("notas.txt"))
    );
    assert_eq!(
        content(&files, "imagem.bin"),
        &FileContent::Binary(vec![0xff, 0x00, 0x10, 0x80])
    );
    assert_eq!(
        content(&files, "grande.txt"),
        &FileContent::Binary(vec![b'a'; 1024 * 1024 + 1])
    );
}

#[test]
fn the_marker_stays_out_of_the_tree_even_when_it_was_committed() {
    let (mut env, checkout, root) = repository();
    assert!(root.join(".trama/checkout.local.json").is_file());
    write(&root, ".trama/notas.md", "notas\n");
    common::git(&root, &["add", "--force", "--", ".trama"]);
    let revision = commit(&root, &[], "com o marcador");

    let timeline = env.db.tree_from_git_revision(checkout, &revision).unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(paths(&files), [".trama/.gitignore", ".trama/notas.md"]);
}

/// Roda o `git` em `dir` com `input` na entrada padrão e devolve a saída, sem a quebra de linha.
fn git_with_input(dir: &Path, args: &[&str], input: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let mut child = Command::new("git")
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

#[test]
fn a_dot_git_folder_in_a_handmade_revision_stays_out_of_the_tree_at_any_level() {
    let (mut env, checkout, root) = repository();
    // O git não deixa pôr `.git` no índice, mas aceita numa árvore montada à mão. Num disco que
    // não diferencia maiúsculas, `.Git` é a mesma pasta.
    let blob = git_with_input(
        &root,
        &["hash-object", "-w", "--stdin"],
        "[core]\n\tfsmonitor = ./pwn\n",
    );
    let dot_git = git_with_input(&root, &["mktree"], &format!("100644 blob {blob}\tconfig\n"));
    let folder = git_with_input(
        &root,
        &["mktree"],
        &format!("040000 tree {dot_git}\t.git\n100644 blob {blob}\tok.txt\n"),
    );
    let top = git_with_input(
        &root,
        &["mktree"],
        &format!(
            "040000 tree {dot_git}\t.Git\n040000 tree {dot_git}\t.git\n040000 tree {folder}\tpasta\n"
        ),
    );
    let revision = common::git(
        &root,
        &[
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
            "commit-tree",
            &top,
            "-m",
            "à mão",
        ],
    )
    .trim()
    .to_owned();

    let timeline = env.db.tree_from_git_revision(checkout, &revision).unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(paths(&files), ["pasta/ok.txt"]);
}

#[test]
fn the_tree_keeps_the_commit_of_the_revision_as_its_base_and_belongs_to_the_checkout_without_mounting()
 {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    let first = commit(&root, &["README.md"], "primeiro");
    write(&root, "README.md", "versão 2\n");
    commit(&root, &["README.md"], "segundo");
    let synced = env.db.sync_checkout(checkout).unwrap();

    let timeline = env.db.tree_from_git_revision(checkout, "HEAD~1").unwrap();

    assert_eq!(timeline.origin_id, None);
    assert!(!timeline.archived);
    let tree = env.db.tree(timeline.tree_id).unwrap();
    assert_eq!(tree.base_revision.as_deref(), Some(first.as_str()));
    assert_eq!(tree.checkout_id, checkout);
    let disk = env.db.tree(synced.timeline.tree_id).unwrap();
    assert_eq!(disk.base_revision, None);
    assert_eq!(disk.checkout_id, checkout);
    assert_eq!(
        env.db.checkout_trees(checkout).unwrap(),
        [disk, tree.clone()]
    );
    // O checkout continua montando a linha do tempo do disco.
    assert_eq!(
        env.db.mounted_timeline(checkout).unwrap(),
        Some(synced.timeline)
    );
    let files = env.db.timeline_files(timeline.id).unwrap();

    env.reopen();

    assert_eq!(env.db.tree(timeline.tree_id).unwrap(), tree);
    assert_eq!(env.db.timeline_files(timeline.id).unwrap(), files);
}

#[test]
fn a_tree_recorded_before_trees_had_a_checkout_belongs_to_the_checkout_that_mounts_its_main_timeline()
 {
    use rusqlite::{Connection, params};
    use trama_core::{TimelineId, Timestamp, TreeId, WorkspaceId};
    use trama_db::{Db, MIGRATIONS};

    let (dir, clock, _) = common::temp_db();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let path = dir.path().join("m2.db");
    let (workspace, checkout, other) = (WorkspaceId::new(), CheckoutId::new(), CheckoutId::new());
    let (tree, main, fork) = (TreeId::new(), TimelineId::new(), TimelineId::new());
    {
        // Um banco na versão 7: uma árvore do primeiro sync, com a linha do tempo principal
        // montada no checkout e um fork montado em outro.
        let conn = Connection::open(&path).unwrap();
        for migration in &MIGRATIONS[..7] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", 7).unwrap();
        conn.execute(
            "INSERT INTO workspaces (id, name, created_at, last_opened_at)
             VALUES (?1, 'projeto', 0, 0)",
            [workspace.as_bytes()],
        )
        .unwrap();
        for id in [other, checkout] {
            conn.execute(
                "INSERT INTO checkouts (id, workspace_id, root_path, vcs, identity, created_at,
                 last_opened_at) VALUES (?1, ?2, ?3, 'none', 'marker', 0, 0)",
                params![id.as_bytes(), workspace.as_bytes(), root.to_str().unwrap()],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO trees (id, created_at) VALUES (?1, 5)",
            [tree.as_bytes()],
        )
        .unwrap();
        for (timeline, origin) in [(main, None), (fork, Some(main))] {
            conn.execute(
                "INSERT INTO timelines (id, tree_id, heads, origin_id, created_at)
                 VALUES (?1, ?2, zeroblob(32), ?3, 5)",
                params![
                    timeline.as_bytes(),
                    tree.as_bytes(),
                    origin.map(|id: TimelineId| *id.as_bytes())
                ],
            )
            .unwrap();
        }
        for (mounted_in, timeline) in [(other, fork), (checkout, main)] {
            conn.execute(
                "INSERT INTO mounts (checkout_id, timeline_id, created_at) VALUES (?1, ?2, 5)",
                params![mounted_in.as_bytes(), timeline.as_bytes()],
            )
            .unwrap();
        }
    }

    let db = Db::open(&path, clock).unwrap();

    let expected = trama_core::Tree {
        id: tree,
        checkout_id: checkout,
        base_revision: None,
        epoch: 0,
        shared: false,
        created_at: Timestamp::from_millis(5),
    };
    assert_eq!(db.tree(tree).unwrap(), expected);
    assert_eq!(db.checkout_trees(checkout).unwrap(), [expected]);
    assert_eq!(db.checkout_trees(other).unwrap(), []);
}

#[test]
fn a_revision_that_does_not_exist_or_is_not_a_commit_is_a_typed_error_and_records_nothing() {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    commit(&root, &["README.md"], "primeiro");
    let blob = common::git(&root, &["rev-parse", "HEAD:README.md"])
        .trim()
        .to_owned();
    let output = env.dir.path().join("saida.txt");
    let option = format!("--output={}", output.display());

    for revision in ["não-existe", "HEAD~5", blob.as_str(), "", option.as_str()] {
        let error = env
            .db
            .tree_from_git_revision(checkout, revision)
            .unwrap_err();
        assert!(
            matches!(&error, DbError::RevisionNotFound { revision: found } if found == revision),
            "{revision:?}: {error:?}"
        );
    }

    assert_eq!(env.db.checkout_trees(checkout).unwrap(), []);
    assert!(!output.exists(), "a revisão virou opção do git");
}

#[test]
fn a_checkout_that_is_not_a_git_repository_is_a_typed_error_and_records_nothing() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;

    let error = env.db.tree_from_git_revision(checkout, "HEAD").unwrap_err();

    assert!(
        matches!(&error, DbError::NotARepository { checkout: id } if *id == checkout.to_string()),
        "{error:?}"
    );
    assert_eq!(env.db.checkout_trees(checkout).unwrap(), []);
}

#[test]
fn a_repository_git_cannot_read_is_a_git_error_and_not_a_missing_revision() {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    commit(&root, &["README.md"], "primeiro");
    fs::write(root.join(".git/config"), "não é config\n").unwrap();

    let error = env.db.tree_from_git_revision(checkout, "HEAD").unwrap_err();

    assert!(matches!(&error, DbError::Sync(_)), "{error:?}");
    assert_eq!(env.db.checkout_trees(checkout).unwrap(), []);
}

#[test]
fn a_checkout_whose_directory_is_gone_is_unavailable_and_records_nothing() {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    commit(&root, &["README.md"], "primeiro");
    fs::remove_dir_all(&root).unwrap();

    let error = env.db.tree_from_git_revision(checkout, "HEAD").unwrap_err();

    assert!(
        matches!(&error, DbError::CheckoutUnavailable { checkout: id } if *id == checkout.to_string()),
        "{error:?}"
    );
    assert_eq!(env.db.checkout_trees(checkout).unwrap(), []);
}

/// Os nomes de hook que o git roda; cada um, se rodar, grava o seu nome em `sentinel`.
#[cfg(unix)]
fn hooks_that_leave(dir: &Path, sentinel: &Path) {
    use std::os::unix::fs::PermissionsExt;

    let names = [
        "applypatch-msg",
        "pre-applypatch",
        "post-applypatch",
        "pre-commit",
        "pre-merge-commit",
        "prepare-commit-msg",
        "commit-msg",
        "post-commit",
        "pre-rebase",
        "post-checkout",
        "post-merge",
        "pre-push",
        "pre-auto-gc",
        "post-rewrite",
        "reference-transaction",
        "fsmonitor-watchman",
        "post-index-change",
    ];
    for name in names {
        let path = dir.join(name);
        write(
            dir,
            name,
            format!("#!/bin/sh\necho {name} >> '{}'\n", sentinel.display()),
        );
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn reading_the_revision_runs_no_hook_of_the_repository() {
    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    let revision = commit(&root, &["README.md"], "primeiro");
    let sentinel = env.dir.path().join("hooks-rodaram.txt");
    hooks_that_leave(&root.join(".git/hooks"), &sentinel);
    let custom = env.dir.path().join("hooks");
    hooks_that_leave(&custom, &sentinel);
    let custom = custom.to_str().unwrap();
    common::git(&root, &["config", "core.hooksPath", custom]);
    let watchman = format!("{custom}/fsmonitor-watchman");
    common::git(&root, &["config", "core.fsmonitor", &watchman]);

    let timeline = env.db.tree_from_git_revision(checkout, &revision).unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(paths(&files), ["README.md"]);
    assert!(
        !sentinel.exists(),
        "rodaram: {}",
        fs::read_to_string(&sentinel).unwrap()
    );
}

/// Marca o processo filho do teste de ambiente hostil, com a raiz do repositório.
const HOSTILE_CHILD: &str = "TRAMA_TEST_HOSTILE_GIT_ROOT";

#[test]
fn the_revision_is_read_the_same_under_a_git_environment_and_configs_that_break_git() {
    if let Some(root) = std::env::var_os(HOSTILE_CHILD) {
        // No processo filho, com o ambiente hostil herdado.
        let (_dir, _clock, mut db) = common::temp_db();
        let checkout = db.open_dir(Path::new(&root)).unwrap().checkout.id;
        let timeline = db.tree_from_git_revision(checkout, "HEAD").unwrap();
        let files = db.timeline_files(timeline.id).unwrap();
        assert_eq!(paths(&files), ["README.md"]);
        assert_eq!(
            content(&files, "README.md"),
            &FileContent::Text("versão 1\n".to_owned())
        );
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    common::git(&root, &["init", "-q"]);
    write(&root, "README.md", "versão 1\n");
    commit(&root, &["README.md"], "primeiro");
    let broken = dir.path().join("quebrada.config");
    fs::write(&broken, "não é config\n").unwrap();
    let home = dir.path().join("home");
    write(&home, ".gitconfig", "não é config\n");
    write(&home, ".config/git/config", "não é config\n");
    fs::create_dir(dir.path().join("objetos-vazios")).unwrap();
    let hostile = [
        ("GIT_CONFIG_GLOBAL", broken.clone()),
        ("GIT_CONFIG_SYSTEM", broken.clone()),
        ("GIT_CONFIG_COUNT", PathBuf::from("1")),
        ("GIT_CONFIG_KEY_0", PathBuf::from("include.path")),
        ("GIT_CONFIG_VALUE_0", broken.clone()),
        ("GIT_DIR", dir.path().join("nenhum")),
        ("GIT_OBJECT_DIRECTORY", dir.path().join("objetos-vazios")),
        ("GIT_TERMINAL_PROMPT", PathBuf::from("1")),
        ("HOME", home.clone()),
        ("XDG_CONFIG_HOME", home.join(".config")),
    ];
    // O ambiente quebra o git que o herda.
    let naive = std::process::Command::new("git")
        .arg("--git-dir")
        .arg(root.join(".git"))
        .args(["rev-parse", "HEAD"])
        .envs(hostile.clone())
        .output()
        .unwrap();
    assert!(!naive.status.success(), "{naive:?}");

    let name = "the_revision_is_read_the_same_under_a_git_environment_and_configs_that_break_git";
    let child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([name, "--exact", "--nocapture", "--test-threads=1"])
        .env(HOSTILE_CHILD, &root)
        .envs(hostile)
        .output()
        .unwrap();

    let stdout = String::from_utf8_lossy(&child.stdout);
    assert!(
        child.status.success() && stdout.contains("1 passed"),
        "{stdout}\n{}",
        String::from_utf8_lossy(&child.stderr)
    );
}

#[test]
fn in_a_linked_git_worktree_the_revision_is_read_from_the_head_of_that_worktree() {
    let (mut env, _, root) = repository();
    write(&root, "README.md", "principal\n");
    commit(&root, &["README.md"], "principal");
    let worktree = env.dir.path().join("ramo");
    let target = worktree.to_str().unwrap();
    common::git(&root, &["worktree", "add", "-q", "-b", "ramo", target]);
    write(&worktree, "README.md", "do ramo\n");
    commit(&worktree, &["README.md"], "no ramo");
    let checkout = env.db.open_dir(&worktree).unwrap().checkout.id;

    let timeline = env.db.tree_from_git_revision(checkout, "HEAD").unwrap();

    let files = env.db.timeline_files(timeline.id).unwrap();
    assert_eq!(
        content(&files, "README.md"),
        &FileContent::Text("do ramo\n".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn the_timeline_of_a_tree_from_a_git_revision_mounts_in_a_new_directory_of_the_same_workspace() {
    use std::os::unix::fs::{PermissionsExt, symlink};

    let (mut env, checkout, root) = repository();
    write(&root, "README.md", "versão 1\n");
    write(&root, "run.sh", "#!/bin/sh\n");
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).unwrap();
    symlink("README.md", root.join("link")).unwrap();
    let revision = commit(&root, &["README.md", "run.sh", "link"], "primeiro");
    write(&root, "README.md", "versão 2\n");
    commit(&root, &["README.md"], "segundo");
    let timeline = env.db.tree_from_git_revision(checkout, &revision).unwrap();
    let dir = fs::canonicalize(env.dir.path()).unwrap().join("agente");

    let mounted = env.db.mount_timeline(timeline.id, &dir).unwrap();

    assert_eq!(mounted.workspace_id, env.opened.workspace.id);
    assert_eq!(mounted.root, dir);
    assert_eq!(
        env.db.mounted_timeline(mounted.id).unwrap(),
        Some(timeline.clone())
    );
    assert_eq!(env.db.mounted_timeline(checkout).unwrap(), None);
    assert_eq!(
        fs::read_to_string(dir.join("README.md")).unwrap(),
        "versão 1\n"
    );
    let mode = fs::metadata(dir.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_ne!(mode & 0o111, 0);
    assert_eq!(
        fs::read_link(dir.join("link")).unwrap(),
        Path::new("README.md")
    );
    assert_eq!(
        env.db.tree(timeline.tree_id).unwrap().base_revision,
        Some(revision)
    );
}
