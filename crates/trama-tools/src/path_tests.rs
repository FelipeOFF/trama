//! Trocas entre a validação e o acesso, sem depender de ganhar uma corrida no scheduler.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use super::{resolve, writable};

struct Checkout {
    _dir: tempfile::TempDir,
    root: PathBuf,
    outside: PathBuf,
}

impl Checkout {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let root = base.join("checkout");
        let outside = base.join("outside");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("data.txt"), "outside secret").unwrap();
        Self {
            _dir: dir,
            root,
            outside,
        }
    }
}

#[test]
fn a_file_replaced_with_a_symlink_after_validation_is_not_read() {
    let checkout = Checkout::new();
    let file = checkout.root.join("data.txt");
    fs::write(&file, "inside").unwrap();
    let checked = resolve(&checkout.root, "data.txt").unwrap();

    fs::remove_file(&file).unwrap();
    symlink(checkout.outside.join("data.txt"), &file).unwrap();

    assert!(checked.read(&checked.real).is_err());
}

#[test]
fn an_ancestor_replaced_with_a_symlink_is_neither_read_nor_listed() {
    let checkout = Checkout::new();
    let folder = checkout.root.join("src");
    fs::create_dir(&folder).unwrap();
    fs::write(folder.join("data.txt"), "inside").unwrap();
    let checked = resolve(&checkout.root, "src/data.txt").unwrap();
    let directory = resolve(&checkout.root, "src").unwrap();

    fs::rename(&folder, checkout.root.join("old-src")).unwrap();
    symlink(&checkout.outside, &folder).unwrap();

    assert!(checked.read(&checked.real).is_err());
    assert!(directory.entries(&directory.real).is_err());
}

#[test]
fn replacing_the_checkout_path_does_not_redirect_its_open_descriptor() {
    let checkout = Checkout::new();
    fs::write(checkout.root.join("data.txt"), "inside").unwrap();
    let checked = resolve(&checkout.root, "data.txt").unwrap();

    fs::rename(&checkout.root, checkout.root.with_file_name("old-checkout")).unwrap();
    symlink(&checkout.outside, &checkout.root).unwrap();

    assert_eq!(checked.read(&checked.real).unwrap(), b"inside");
    let listed = checked.entries(&checked.root).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].path, checked.root.join("data.txt"));
    assert_eq!(checked.entries(&checked.root).unwrap().len(), 1);
}

#[test]
fn descriptor_access_refuses_paths_outside_the_root_and_parent_components() {
    let checkout = Checkout::new();
    let checked = resolve(&checkout.root, ".").unwrap();

    assert!(checked.read(&checkout.outside.join("data.txt")).is_err());
    assert!(
        checked
            .read(&checkout.root.join("../outside/data.txt"))
            .is_err()
    );
    assert!(resolve(&checkout.root.join("missing"), ".").is_err());
}

#[test]
fn reading_a_fifo_returns_an_error_without_waiting_for_a_writer() {
    let checkout = Checkout::new();
    let pipe = checkout.root.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let checked = resolve(&checkout.root, "pipe").unwrap();
    let (sent, received) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sent.send(checked.read(&checked.real)).unwrap();
    });
    // Folgado para a máquina carregada: só a leitura presa num escritor passa disso.
    let result = received.recv_timeout(Duration::from_secs(60));
    // Solta a implementação antiga antes de falhar, para não deixar a thread presa no teste.
    if result.is_err() {
        let mut writer = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&pipe)
            .unwrap();
        writer.write_all(b"released").unwrap();
    }
    reader.join().unwrap();
    let error = result
        .expect("a leitura do FIFO ficou esperando um escritor")
        .unwrap_err();
    assert!(error.to_string().contains("regular files"), "{error}");
}

#[test]
fn replacing_a_file_is_atomic_for_existing_readers_and_preserves_its_mode() {
    let checkout = Checkout::new();
    let path = checkout.root.join("script.sh");
    fs::write(&path, "old content").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    let mut reading = fs::File::open(&path).unwrap();
    let checked = writable(&checkout.root, "script.sh").unwrap();

    checked.write(&checked.real, b"new content", false).unwrap();

    let mut original = String::new();
    reading.read_to_string(&mut original).unwrap();
    assert_eq!(original, "old content");
    assert_eq!(fs::read_to_string(&path).unwrap(), "new content");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o755
    );
    assert_eq!(fs::read_dir(&checkout.root).unwrap().count(), 1);
}

#[test]
fn a_failed_new_file_commit_preserves_the_existing_file_and_removes_its_temporary() {
    let checkout = Checkout::new();
    let checked = writable(&checkout.root, "new.txt").unwrap();
    fs::write(&checked.real, "created by another call").unwrap();

    assert!(checked.write(&checked.real, b"replacement", true).is_err());

    assert_eq!(
        fs::read_to_string(&checked.real).unwrap(),
        "created by another call"
    );
    assert_eq!(fs::read_dir(&checkout.root).unwrap().count(), 1);
}

#[test]
fn a_file_replaced_with_a_symlink_is_not_written_or_truncated() {
    let checkout = Checkout::new();
    let path = checkout.root.join("data.txt");
    fs::write(&path, "inside").unwrap();
    let checked = writable(&checkout.root, "data.txt").unwrap();
    fs::remove_file(&path).unwrap();
    symlink(checkout.outside.join("data.txt"), &path).unwrap();

    assert!(checked.write(&checked.real, b"changed", false).is_err());
    assert_eq!(
        fs::read_to_string(checkout.outside.join("data.txt")).unwrap(),
        "outside secret"
    );
    assert!(fs::symlink_metadata(&path).unwrap().is_symlink());
}

#[test]
fn writing_refuses_a_fifo_even_when_a_reader_is_connected() {
    let checkout = Checkout::new();
    let pipe = checkout.root.join("pipe");
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&pipe)
            .status()
            .unwrap()
            .success()
    );
    let _reader = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&pipe)
        .unwrap();
    let checked = writable(&checkout.root, "pipe").unwrap();

    let error = checked.write(&checked.real, b"data", false).unwrap_err();

    assert!(error.to_string().contains("regular files"), "{error}");
    assert_eq!(fs::read_dir(&checkout.root).unwrap().count(), 1);
}

#[test]
fn a_path_with_a_redaction_marker_is_refused_before_anything_is_written() {
    let checkout = Checkout::new();

    for path in ["[redacted:API_TOKEN].txt", "dir/[redacted]/a.txt"] {
        let error = writable(&checkout.root, path).unwrap_err();

        assert!(error.contains("redaction marker"), "{error}");
    }
    assert!(writable(&checkout.root, "redacted.txt").is_ok());
}
