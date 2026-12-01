//! The image bytes of the Delta's database (#193, L125): read-only, through the WAL, by the `oid`
//! in hex, from a copy of the database.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use rusqlite::{Connection, params};
use trama_db::read_delta_blobs;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nsintetico";

fn copy_database(from: &Path, to: &Path, files: &[&str]) {
    fs::create_dir_all(to).unwrap();
    for file in files {
        let source = from.join(file);
        if source.exists() {
            fs::copy(source, to.join(file)).unwrap();
        }
    }
}

/// A Delta database with one row in the main file and one only in the WAL, copied while the
/// connection that wrote them is still open, as the import copies the Delta's files.
fn delta_database(dir: &Path) -> std::path::PathBuf {
    let original = dir.join("original");
    fs::create_dir_all(&original).unwrap();
    let conn = Connection::open(original.join("data.sqlite")).unwrap();
    conn.pragma_update(None, "journal_mode", "WAL").unwrap();
    conn.execute_batch(
        "CREATE TABLE local_history_blobs (history_key TEXT NOT NULL, oid TEXT NOT NULL,
         contents BLOB, pending_upload INTEGER NOT NULL DEFAULT 0);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_history_blobs (history_key, oid, contents) VALUES ('h1', ?1, ?2)",
        params!["0a1b", b"no arquivo principal".as_slice()],
    )
    .unwrap();
    conn.pragma_update(None, "wal_checkpoint", "TRUNCATE")
        .unwrap();
    conn.pragma_update(None, "wal_autocheckpoint", 0).unwrap();
    conn.execute(
        "INSERT INTO local_history_blobs (history_key, oid, contents) VALUES ('h1', ?1, ?2)",
        params!["2c3d", PNG],
    )
    .unwrap();
    let copy = dir.join("copia");
    copy_database(
        &original,
        &copy,
        &["data.sqlite", "data.sqlite-wal", "data.sqlite-shm"],
    );
    drop(conn);
    copy.join("data.sqlite")
}

#[test]
fn a_row_only_in_the_wal_is_read_from_the_copy() {
    let dir = tempfile::tempdir().unwrap();
    let database = delta_database(dir.path());

    let blobs = read_delta_blobs(&database, ["2c3d", "0A1B", "ffff"]).unwrap();

    assert_eq!(blobs.get("2c3d").map(Vec::as_slice), Some(PNG));
    assert_eq!(
        blobs.get("0A1B").map(Vec::as_slice),
        Some(b"no arquivo principal".as_slice())
    );
    assert!(!blobs.contains_key("ffff"));
    // Without the WAL, the last row is not there: the read above went through it.
    let without_wal = dir.path().join("sem-wal");
    copy_database(&dir.path().join("copia"), &without_wal, &["data.sqlite"]);
    let main_only = read_delta_blobs(&without_wal.join("data.sqlite"), ["2c3d"]).unwrap();
    assert!(main_only.is_empty());
}

#[test]
fn an_oid_kept_as_bytes_matches_its_hex() {
    let dir = tempfile::tempdir().unwrap();
    let database = dir.path().join("data.sqlite");
    let conn = Connection::open(&database).unwrap();
    conn.execute_batch(
        "CREATE TABLE local_history_blobs (history_key TEXT, oid BLOB, contents BLOB,
         pending_upload INTEGER);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO local_history_blobs (history_key, oid, contents) VALUES ('h', ?1, ?2)",
        params![vec![0xab_u8, 0xcd], PNG],
    )
    .unwrap();
    drop(conn);

    let blobs = read_delta_blobs(&database, ["abcd", "abc", "zz"]).unwrap();

    assert_eq!(blobs.len(), 1);
    assert_eq!(blobs.get("abcd").map(Vec::as_slice), Some(PNG));
}

#[test]
fn the_reader_does_not_write_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let database = delta_database(dir.path());
    let before: Vec<_> = ["data.sqlite", "data.sqlite-wal"]
        .iter()
        .map(|file| fs::read(database.with_file_name(file)).unwrap())
        .collect();

    read_delta_blobs(&database, ["2c3d"]).unwrap();

    let after: Vec<_> = ["data.sqlite", "data.sqlite-wal"]
        .iter()
        .map(|file| fs::read(database.with_file_name(file)).unwrap())
        .collect();
    assert_eq!(before, after);
    assert!(read_delta_blobs(&dir.path().join("nada.sqlite"), ["2c3d"]).is_err());
}
