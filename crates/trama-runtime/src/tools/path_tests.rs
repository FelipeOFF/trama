//! Trocas entre a validação e o acesso, sem depender de ganhar uma corrida no scheduler.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Duration;

use super::resolve;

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
    let result = received.recv_timeout(Duration::from_secs(1));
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
