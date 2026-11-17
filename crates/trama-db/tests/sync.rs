//! Sync do checkout com a árvore: o primeiro sync cria a árvore e a linha do tempo principal a
//! partir do disco, e a leitura da linha do tempo devolve os arquivos.

mod common;

use std::fs;
use std::path::{Path, PathBuf};

use trama_db::{FileContent, TimelineFile};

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
