// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::fs;

use trama_core::{FixedClock, Timestamp};

use super::*;

fn count(db: &Db, table: &str, tree: TreeId) -> i64 {
    db.conn
        .query_row(
            &format!("SELECT count(*) FROM {table} WHERE tree_id = ?1"),
            [tree.as_bytes()],
            |row| row.get(0),
        )
        .unwrap()
}

// O descarte só aparece no espaço gravado; a API pública ainda não lista as mudanças.
#[test]
fn compacting_keeps_only_the_epoch_change_and_the_blobs_of_the_state() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("projeto");
    fs::create_dir(&root).unwrap();
    let clock = FixedClock::at(Timestamp::from_millis(0));
    let mut db = Db::open(&dir.path().join("trama.db"), clock).unwrap();
    let checkout = db.open_workspace(&root).unwrap().checkout.id;
    fs::write(root.join("velho.bin"), [0xff, 0x00]).unwrap();
    fs::write(root.join("fica.bin"), [0xff, 0x01]).unwrap();
    let main = db.sync_checkout(checkout).unwrap().timeline;
    fs::remove_file(root.join("velho.bin")).unwrap();
    fs::write(root.join("a.txt"), "a\n").unwrap();
    db.sync_checkout(checkout).unwrap();
    assert!(count(&db, "tree_changes", main.tree_id) > 1);
    assert_eq!(count(&db, "blobs", main.tree_id), 2);

    db.compact_tree(main.tree_id).unwrap();

    assert_eq!(count(&db, "tree_changes", main.tree_id), 1);
    assert_eq!(count(&db, "blobs", main.tree_id), 1);
    let kept: Vec<u8> = db
        .conn
        .query_row(
            "SELECT hash FROM blobs WHERE tree_id = ?1",
            [main.tree_id.as_bytes()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(kept, ContentHash::of(&[0xff, 0x01]).as_bytes());
}
