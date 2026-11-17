//! Árvore a partir de uma revisão git: os arquivos da revisão entram numa árvore nova, que guarda
//! a revisão base, sem que o git rode hooks ou peça nada no terminal.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_core::CheckoutId;
use trama_db::{FileContent, TimelineFile};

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
