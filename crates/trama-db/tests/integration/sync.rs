//! Sync do checkout com a árvore: o primeiro sync cria a árvore e a linha do tempo principal a
//! partir do disco, e a leitura da linha do tempo devolve os arquivos.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_db::{DbError, FileContent, SyncWarning, TimelineFile};

fn write(root: &Path, relative: &str, body: impl AsRef<[u8]>) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Caminho e texto de cada arquivo; um arquivo que não é texto sai com `None`.
fn texts(files: &[TimelineFile]) -> Vec<(PathBuf, Option<String>)> {
    files
        .iter()
        .map(|file| {
            let text = match &file.content {
                FileContent::Text(text) => Some(text.clone()),
                _ => None,
            };
            (file.path.clone(), text)
        })
        .collect()
}

fn text(path: &str, body: &str) -> (PathBuf, Option<String>) {
    (PathBuf::from(path), Some(body.to_owned()))
}

#[test]
fn the_first_sync_creates_the_tree_and_the_main_timeline_mounted_in_the_checkout_from_disk() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "README.md", "olá\n");
    write(&root, "src/main.rs", "fn main() {}\n");

    let synced = env.db.sync_checkout(checkout).unwrap();

    assert!(synced.warnings.is_empty());
    assert_eq!(synced.timeline.origin_id, None);
    assert!(!synced.timeline.archived);
    assert_eq!(
        env.db.mounted_timeline(checkout).unwrap(),
        Some(synced.timeline.clone())
    );
    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        texts(&files),
        [
            text(".trama/.gitignore", "checkout.local.json\n"),
            text("README.md", "olá\n"),
            text("src/main.rs", "fn main() {}\n"),
        ]
    );
}

#[test]
fn a_later_sync_brings_the_files_created_edited_and_deleted_on_disk_to_the_mounted_timeline() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    fs::remove_dir_all(root.join(".trama")).unwrap();
    write(&root, "editado.txt", "antes\n");
    write(&root, "apagado.txt", "some\n");
    let first = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(first.timeline.id).unwrap();

    write(&root, "editado.txt", "depois, mais longo\n");
    fs::remove_file(root.join("apagado.txt")).unwrap();
    write(&root, "novo/criado.txt", "novo\n");
    let second = env.db.sync_checkout(checkout).unwrap();

    assert_eq!(second.timeline.id, first.timeline.id);
    let after = env.db.timeline_files(second.timeline.id).unwrap();
    assert_eq!(
        texts(&after),
        [
            text("editado.txt", "depois, mais longo\n"),
            text("novo/criado.txt", "novo\n"),
        ]
    );
    let edited = |files: &[TimelineFile]| {
        files
            .iter()
            .find(|file| file.path == Path::new("editado.txt"))
            .unwrap()
            .id
    };
    assert_eq!(edited(&after), edited(&before));
}

fn paths(files: &[TimelineFile]) -> Vec<&str> {
    files
        .iter()
        .map(|file| file.path.to_str().unwrap())
        .collect()
}

#[test]
fn the_sync_follows_the_gitignore_of_a_directory_without_git() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    fs::remove_dir_all(root.join(".trama")).unwrap();
    // Um .gitignore acima do checkout não vale para ele.
    write(env.dir.path(), ".gitignore", "*.md\n");
    write(&root, ".gitignore", "target/\n*.log\n!keep.log\n");
    write(&root, "README.md", "leia\n");
    write(&root, "target/debug/app", "binário");
    write(&root, "erro.log", "erro\n");
    write(&root, "keep.log", "fica\n");
    write(&root, "src/.gitignore", "gen/\n");
    write(&root, "src/gen/out.rs", "// gerado\n");
    write(&root, "src/lib.rs", "// lib\n");
    write(&root, ".env", "A=1\n");

    let synced = env.db.sync_checkout(checkout).unwrap();

    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        paths(&files),
        [
            ".env",
            ".gitignore",
            "README.md",
            "keep.log",
            "src/.gitignore",
            "src/lib.rs"
        ]
    );
}

#[test]
fn the_sync_never_brings_dot_git_nor_the_marker_and_versions_the_rest_of_dot_trama() {
    let mut env = common::env();
    let root = env.opened.checkout.root.clone();
    common::git(&root, &["init", "-q"]);
    let checkout = env.db.open_workspace(&root).unwrap().checkout.id;
    write(&root, "vendor/lib/.git", "gitdir: ../../.git/modules/lib\n");
    write(&root, "vendor/lib/lib.rs", "// lib\n");
    // Sem o .gitignore de .trama/, o marcador continua fora.
    fs::remove_file(root.join(".trama/.gitignore")).unwrap();
    write(&root, ".trama/checkout.local.json.tmp", "{}");
    write(&root, ".trama/notas.md", "notas\n");
    assert!(root.join(".trama/checkout.local.json").is_file());

    let synced = env.db.sync_checkout(checkout).unwrap();

    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(paths(&files), [".trama/notas.md", "vendor/lib/lib.rs"]);
}

fn content<'a>(files: &'a [TimelineFile], path: &str) -> &'a FileContent {
    &files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} não está na linha do tempo"))
        .content
}

#[cfg(unix)]
#[test]
fn utf8_text_up_to_one_mib_is_text_the_rest_is_whole_binary_and_a_symlink_is_a_link() {
    use std::os::unix::fs::symlink;

    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let limit = 1024 * 1024;
    write(&root, "texto.txt", "olá\r\nmundo ✓\n");
    // O limite é em bytes; cada caractere tem 4, o que poupa o Automerge de 1 Mi de caracteres.
    let at_limit = "🙂".repeat(limit / 4);
    write(&root, "limite.txt", &at_limit);
    write(&root, "grande.txt", "a".repeat(limit + 1));
    write(&root, "imagem.bin", [0xff, 0x00, 0x10, 0x80]);
    write(&root, "copia.bin", [0xff, 0x00, 0x10, 0x80]);
    write(env.dir.path(), "fora/segredo.txt", "fora do checkout\n");
    symlink("texto.txt", root.join("link-arquivo")).unwrap();
    symlink("../fora", root.join("link-fora")).unwrap();

    let synced = env.db.sync_checkout(checkout).unwrap();

    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        content(&files, "texto.txt"),
        &FileContent::Text("olá\r\nmundo ✓\n".to_owned())
    );
    assert_eq!(content(&files, "limite.txt"), &FileContent::Text(at_limit));
    assert_eq!(
        content(&files, "grande.txt"),
        &FileContent::Binary(vec![b'a'; limit + 1])
    );
    for binary in ["imagem.bin", "copia.bin"] {
        assert_eq!(
            content(&files, binary),
            &FileContent::Binary(vec![0xff, 0x00, 0x10, 0x80])
        );
    }
    assert_eq!(
        content(&files, "link-arquivo"),
        &FileContent::Link(PathBuf::from("texto.txt"))
    );
    assert_eq!(
        content(&files, "link-fora"),
        &FileContent::Link(PathBuf::from("../fora"))
    );
    assert!(
        !paths(&files)
            .iter()
            .any(|path| path.starts_with("link-fora/"))
    );
}

fn executable(files: &[TimelineFile], path: &str) -> bool {
    files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap()
        .executable
}

#[cfg(unix)]
#[test]
fn the_sync_keeps_the_executable_bit_of_each_file() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let mode = |path: &str, mode: u32| {
        fs::set_permissions(root.join(path), fs::Permissions::from_mode(mode)).unwrap();
    };
    write(&root, "run.sh", "#!/bin/sh\n");
    write(&root, "notas.txt", "notas\n");
    mode("run.sh", 0o755);
    mode("notas.txt", 0o644);
    let first = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(first.timeline.id).unwrap();
    assert!(executable(&before, "run.sh"));
    assert!(!executable(&before, "notas.txt"));

    // Mudar só o modo não muda o mtime.
    mode("run.sh", 0o644);
    mode("notas.txt", 0o744);
    env.db.sync_checkout(checkout).unwrap();

    let after = env.db.timeline_files(first.timeline.id).unwrap();
    assert!(!executable(&after, "run.sh"));
    assert!(executable(&after, "notas.txt"));
    assert_eq!(texts(&after), texts(&before));
}

fn id_of(files: &[TimelineFile], path: &str) -> trama_core::FileId {
    files
        .iter()
        .find(|file| file.path == Path::new(path))
        .unwrap_or_else(|| panic!("{path} não está na linha do tempo"))
        .id
}

#[test]
fn a_file_that_disappears_while_another_with_the_same_content_appears_is_a_rename() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "velho.txt", "o mesmo conteúdo\n");
    write(&root, "imagem.bin", [0xff, 0xfe, 0x00]);
    write(&root, "editado.txt", "antes\n");
    let first = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(first.timeline.id).unwrap();

    fs::create_dir(root.join("pasta")).unwrap();
    fs::rename(root.join("velho.txt"), root.join("pasta/novo.txt")).unwrap();
    fs::rename(root.join("imagem.bin"), root.join("foto.bin")).unwrap();
    // Renomear e editar no mesmo sync não é renomeação: o conteúdo mudou.
    fs::remove_file(root.join("editado.txt")).unwrap();
    write(&root, "outro.txt", "depois\n");
    env.db.sync_checkout(checkout).unwrap();

    let after = env.db.timeline_files(first.timeline.id).unwrap();
    assert_eq!(
        paths(&after),
        [
            ".trama/.gitignore",
            "foto.bin",
            "outro.txt",
            "pasta/novo.txt"
        ]
    );
    assert_eq!(id_of(&after, "pasta/novo.txt"), id_of(&before, "velho.txt"));
    assert_eq!(id_of(&after, "foto.bin"), id_of(&before, "imagem.bin"));
    assert_ne!(id_of(&after, "outro.txt"), id_of(&before, "editado.txt"));
    assert_eq!(
        content(&after, "foto.bin"),
        &FileContent::Binary(vec![0xff, 0xfe, 0x00])
    );
}

#[cfg(unix)]
#[test]
fn in_a_checkout_without_write_permission_the_sync_only_imports_and_warns_why() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "leitura.txt", "só leitura\n");
    fs::set_permissions(&root, fs::Permissions::from_mode(0o555)).unwrap();

    let read_only = env.db.sync_checkout(checkout);
    fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
    let read_only = read_only.unwrap();

    assert!(matches!(
        read_only.warnings.as_slice(),
        [SyncWarning::NotWritable { reason }] if !reason.is_empty()
    ));
    let files = env.db.timeline_files(read_only.timeline.id).unwrap();
    assert_eq!(
        content(&files, "leitura.txt"),
        &FileContent::Text("só leitura\n".to_owned())
    );
    let writable = env.db.sync_checkout(checkout).unwrap();
    assert!(writable.warnings.is_empty());
    let entries: Vec<_> = fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name())
        .collect();
    assert_eq!(
        entries.len(),
        2,
        "o sync não deixa arquivo no checkout: {entries:?}"
    );
}

#[test]
fn the_tree_the_timeline_and_the_mount_survive_reopening_the_database() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\n");
    write(&root, "b.bin", [0x00, 0xff]);
    let first = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(first.timeline.id).unwrap();

    env.reopen();

    assert_eq!(
        env.db.mounted_timeline(checkout).unwrap(),
        Some(first.timeline.clone())
    );
    assert_eq!(env.db.timeline_files(first.timeline.id).unwrap(), before);
    write(&root, "a.txt", "um e dois\n");
    let second = env.db.sync_checkout(checkout).unwrap();
    assert_eq!(second.timeline, first.timeline);
    let after = env.db.timeline_files(first.timeline.id).unwrap();
    assert_eq!(
        content(&after, "a.txt"),
        &FileContent::Text("um e dois\n".to_owned())
    );
    assert_eq!(id_of(&after, "a.txt"), id_of(&before, "a.txt"));
    assert_eq!(content(&after, "b.bin"), content(&before, "b.bin"));
}

#[test]
fn an_edit_right_after_a_sync_with_the_same_size_and_mtime_enters_the_next_sync() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    let path = root.join("a.txt");
    write(&root, "a.txt", "aaa\n");
    let mtime = fs::metadata(&path).unwrap().modified().unwrap();
    let synced = env.db.sync_checkout(checkout).unwrap();

    // Num relógio de disco grosso, a edição logo depois do sync fica com o mesmo mtime.
    write(&root, "a.txt", "bbb\n");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(mtime)
        .unwrap();
    env.db.sync_checkout(checkout).unwrap();

    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        content(&files, "a.txt"),
        &FileContent::Text("bbb\n".to_owned())
    );
}

#[test]
fn the_sync_of_a_checkout_whose_directory_is_gone_fails_and_keeps_the_timeline() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\n");
    let synced = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(synced.timeline.id).unwrap();

    fs::remove_dir_all(&root).unwrap();
    let error = env.db.sync_checkout(checkout).unwrap_err();

    assert!(
        matches!(&error, DbError::CheckoutUnavailable { checkout: id } if *id == checkout.to_string()),
        "{error:?}"
    );
    assert_eq!(env.db.timeline_files(synced.timeline.id).unwrap(), before);
}

#[cfg(unix)]
#[test]
fn a_sync_that_cannot_read_a_file_records_nothing() {
    use std::os::unix::fs::PermissionsExt;

    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\n");
    let synced = env.db.sync_checkout(checkout).unwrap();
    let before = env.db.timeline_files(synced.timeline.id).unwrap();

    write(&root, "a.txt", "um e dois\n");
    write(&root, "trancado.txt", "segredo\n");
    let locked = root.join("trancado.txt");
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o000)).unwrap();
    let result = env.db.sync_checkout(checkout);
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o644)).unwrap();

    assert!(matches!(result, Err(DbError::Sync(_))), "{result:?}");
    assert_eq!(env.db.timeline_files(synced.timeline.id).unwrap(), before);
    env.db.sync_checkout(checkout).unwrap();
    let after = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        content(&after, "a.txt"),
        &FileContent::Text("um e dois\n".to_owned())
    );
}

#[cfg(unix)]
#[test]
fn a_link_whose_target_is_not_utf8_stops_the_sync_with_a_typed_error_and_records_nothing() {
    use std::ffi::OsStr;
    use std::os::unix::ffi::OsStrExt;
    use trama_sync::SyncError;

    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    write(&root, "a.txt", "um\n");
    std::os::unix::fs::symlink(OsStr::from_bytes(b"\xffalvo"), root.join("link")).unwrap();

    let error = env.db.sync_checkout(checkout).unwrap_err();

    assert!(
        matches!(&error, DbError::Sync(SyncError::NonUtf8Path { path }) if *path == root.join("link")),
        "{error:?}"
    );
    assert_eq!(env.db.mounted_timeline(checkout).unwrap(), None);
}

#[test]
fn a_gitignore_that_is_not_a_regular_file_neither_holds_the_sync_nor_ignores_anything() {
    let mut env = common::env();
    let checkout = env.opened.checkout.id;
    let root = env.opened.checkout.root.clone();
    fs::remove_dir_all(root.join(".trama")).unwrap();
    write(&root, "src/.gitignore", "*.log\n");
    write(&root, "src/erro.log", "erro\n");
    write(&root, "src/main.rs", "fn main() {}\n");
    write(&root, "notes.log", "fica\n");
    let fifo = root.join(".gitignore");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&fifo)
            .status()
            .unwrap()
            .success()
    );

    let synced = env.db.sync_checkout(checkout).unwrap();

    let files = env.db.timeline_files(synced.timeline.id).unwrap();
    assert_eq!(
        paths(&files),
        ["notes.log", "src/.gitignore", "src/main.rs"]
    );
}
