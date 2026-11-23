//! Uma entrada pode mudar depois de a caminhada reconhecer o arquivo regular.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::io::Write;
use std::os::unix::fs::symlink;
use std::sync::mpsc;
use std::time::Duration;

use super::{Found, OutputMode, Regex, path};

#[test]
fn grep_does_not_read_a_walked_file_or_ancestor_replaced_with_an_external_symlink() {
    let regex = Regex::new(r"\bsecret\b").unwrap();
    for replace_parent in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("checkout");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("src/data.txt"), "inside").unwrap();
        fs::write(outside.join("data.txt"), "outside secret").unwrap();
        let target = path::resolve(&root, "src").unwrap();
        let file = target.entries(&target.real).unwrap().remove(0).path;

        if replace_parent {
            fs::rename(root.join("src"), root.join("old-src")).unwrap();
            symlink(&outside, root.join("src")).unwrap();
        } else {
            fs::remove_file(&file).unwrap();
            symlink(outside.join("data.txt"), &file).unwrap();
        }
        let mut found = Found::new(OutputMode::Lines, 50);
        found.search(&target, &file, &regex);

        assert_eq!(
            found.shown(std::slice::from_ref(&target), "secret"),
            "No matches for `secret`."
        );
    }
}

#[test]
fn grep_expansion_does_not_read_a_matched_file_or_ancestor_replaced_with_an_external_symlink() {
    let regex = Regex::new(r"\bneedle\b").unwrap();
    for replace_parent in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("checkout");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(
            root.join("src/data.rs"),
            "fn original() {\n    needle();\n}\n",
        )
        .unwrap();
        fs::write(outside.join("data.rs"), "fn secret() {\n    needle();\n}\n").unwrap();
        let target = path::resolve(&root, "src/data.rs").unwrap();
        let mut found = Found::new(OutputMode::Lines, 50);
        found.search(&target, &target.real, &regex);

        if replace_parent {
            fs::rename(root.join("src"), root.join("old-src")).unwrap();
            symlink(&outside, root.join("src")).unwrap();
        } else {
            fs::remove_file(&target.real).unwrap();
            symlink(outside.join("data.rs"), &target.real).unwrap();
        }

        let shown = found.shown(std::slice::from_ref(&target), "needle");
        assert!(shown.contains("2:    needle();"), "{shown}");
        assert!(!shown.contains("secret"), "{shown}");
    }
}

#[test]
fn grep_expansion_uses_the_original_checkout_after_its_path_is_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    let outside = dir.path().join("outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("data.rs"), "fn original() {\n    needle();\n}\n").unwrap();
    fs::write(outside.join("data.rs"), "fn secret() {\n    needle();\n}\n").unwrap();
    let target = path::resolve(&root, "data.rs").unwrap();
    let mut found = Found::new(OutputMode::Lines, 50);
    found.search(&target, &target.real, &Regex::new(r"\bneedle\b").unwrap());

    fs::rename(&root, dir.path().join("old-checkout")).unwrap();
    symlink(&outside, &root).unwrap();

    let shown = found.shown(std::slice::from_ref(&target), "needle");
    assert!(shown.contains("fn original"), "{shown}");
    assert!(shown.contains("2:    needle();"), "{shown}");
    assert!(!shown.contains("secret"), "{shown}");
}

#[test]
fn grep_expansion_does_not_wait_for_a_matched_file_replaced_with_a_fifo() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("data.txt");
    fs::write(&file, "needle\n").unwrap();
    let target = path::resolve(dir.path(), "data.txt").unwrap();
    let mut found = Found::new(OutputMode::Lines, 50);
    found.search(&target, &target.real, &Regex::new(r"\bneedle\b").unwrap());
    fs::remove_file(&file).unwrap();
    assert!(
        std::process::Command::new("mkfifo")
            .arg(&file)
            .status()
            .unwrap()
            .success()
    );
    let (sent, received) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        sent.send(found.shown(std::slice::from_ref(&target), "needle"))
            .unwrap();
    });
    // Folgado para a máquina carregada: só a leitura presa num escritor passa disso.
    let result = received.recv_timeout(Duration::from_secs(60));
    // Release a blocked reader before failing the assertion.
    if result.is_err() {
        let mut writer = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&file)
            .unwrap();
        writer.write_all(b"released").unwrap();
    }
    reader.join().unwrap();

    assert_eq!(result.unwrap(), "## data.txt:1\n1:needle\n");
}
