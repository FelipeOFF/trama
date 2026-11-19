//! Abertura do banco local: criação, migrations, recusa de schema mais novo e pragmas.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::{Path, PathBuf};

use rusqlite::Connection;
use tempfile::TempDir;
use trama_core::{FixedClock, SystemClock, Timestamp};
use trama_db::{Db, DbError, MIGRATIONS, SCHEMA_VERSION};

const CREATED_AT: Timestamp = Timestamp::from_millis(1_763_312_400_123);

fn temp_db() -> (TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trama.db");
    (dir, path)
}

fn raw(path: &Path) -> Connection {
    Connection::open(path).unwrap()
}

#[test]
fn opening_a_missing_file_creates_the_current_schema_and_stores_its_version() {
    let (_dir, path) = temp_db();
    assert!(!path.exists());

    let db = Db::open(&path, FixedClock::at(CREATED_AT)).unwrap();

    assert!(path.exists());
    assert_eq!(db.info().unwrap().schema_version, SCHEMA_VERSION);
    drop(db);
    let conn = raw(&path);
    let stored: u32 = conn
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(stored, SCHEMA_VERSION);
    let applied: Vec<(u32, String)> = conn
        .prepare("SELECT version, name FROM schema_migrations ORDER BY version")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let expected: Vec<(u32, String)> = MIGRATIONS
        .iter()
        .map(|migration| (migration.version, migration.name.to_owned()))
        .collect();
    assert_eq!(applied, expected);
}

#[test]
fn opening_an_older_database_applies_pending_migrations_and_keeps_its_data() {
    let (_dir, path) = temp_db();
    {
        let conn = raw(&path);
        conn.execute_batch(
            "CREATE TABLE notes (body TEXT NOT NULL);
             INSERT INTO notes (body) VALUES ('antes da migration');",
        )
        .unwrap();
        let version: u32 = conn
            .pragma_query_value(None, "user_version", |row| row.get(0))
            .unwrap();
        assert_eq!(version, 0);
    }

    let db = Db::open(&path, FixedClock::at(CREATED_AT)).unwrap();

    assert_eq!(db.info().unwrap().schema_version, SCHEMA_VERSION);
    drop(db);
    let body: String = raw(&path)
        .query_row("SELECT body FROM notes", [], |row| row.get(0))
        .unwrap();
    assert_eq!(body, "antes da migration");
}

#[test]
fn reopening_does_not_apply_migrations_again_or_change_the_identity() {
    let (_dir, path) = temp_db();
    let first = Db::open(&path, FixedClock::at(CREATED_AT))
        .unwrap()
        .info()
        .unwrap();

    let later = FixedClock::at(Timestamp::from_millis(CREATED_AT.as_millis() + 60_000));
    let second = Db::open(&path, later).unwrap().info().unwrap();

    assert_eq!(first, second);
    let rows: u32 = raw(&path)
        .query_row("SELECT count(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows as usize, MIGRATIONS.len());
}

#[test]
fn a_migration_that_would_leave_a_broken_reference_is_refused_and_the_schema_stays_as_it_was() {
    let (_dir, path) = temp_db();
    let before = MIGRATIONS.len() - 1;
    {
        // Um checkout que aponta para um workspace que não existe, gravado sem foreign keys.
        let conn = raw(&path);
        conn.pragma_update(None, "foreign_keys", false).unwrap();
        for migration in &MIGRATIONS[..before] {
            conn.execute_batch(migration.sql).unwrap();
        }
        conn.pragma_update(None, "user_version", u32::try_from(before).unwrap())
            .unwrap();
        conn.execute(
            "INSERT INTO checkouts (id, workspace_id, root_path, vcs, identity, created_at,
             last_opened_at) VALUES (?1, ?2, '/sumiu', 'none', 'marker', 0, 0)",
            [[1u8; 16], [2u8; 16]],
        )
        .unwrap();
    }

    let error = Db::open(&path, FixedClock::at(CREATED_AT)).unwrap_err();

    assert!(
        matches!(
            &error,
            DbError::BrokenReference { version, table }
                if *version == SCHEMA_VERSION && table == "checkouts"
        ),
        "{error:?}"
    );
    let stored: u32 = raw(&path)
        .pragma_query_value(None, "user_version", |row| row.get(0))
        .unwrap();
    assert_eq!(stored as usize, before);
}

#[test]
fn a_newer_schema_is_refused_with_a_typed_error_and_the_file_is_left_intact() {
    let (dir, path) = temp_db();
    {
        let conn = raw(&path);
        conn.execute_batch("CREATE TABLE future (value TEXT); INSERT INTO future VALUES ('x');")
            .unwrap();
        conn.pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
    }
    let before = std::fs::read(&path).unwrap();

    let error = Db::open(&path, FixedClock::at(CREATED_AT)).unwrap_err();

    assert!(matches!(
        error,
        DbError::SchemaTooNew { found, supported }
            if found == SCHEMA_VERSION + 1 && supported == SCHEMA_VERSION
    ));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let mut names: Vec<_> = std::fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(names, ["trama.db"], "nem WAL nem SHM foram criados");
}

#[test]
fn every_connection_uses_wal_and_foreign_keys() {
    let (_dir, path) = temp_db();

    let db = Db::open(&path, SystemClock).unwrap();

    let settings = db.settings().unwrap();
    assert_eq!(settings.journal_mode, "wal");
    assert!(settings.foreign_keys);
    drop(db);
    let reopened = Db::open(&path, SystemClock).unwrap().settings().unwrap();
    assert_eq!(reopened, settings);
    let on_disk: String = raw(&path)
        .pragma_query_value(None, "journal_mode", |row| row.get(0))
        .unwrap();
    assert_eq!(on_disk, "wal");
}

#[test]
fn a_connection_that_cannot_use_wal_is_refused_with_a_typed_error() {
    let error = Db::open(Path::new(":memory:"), FixedClock::at(CREATED_AT)).unwrap_err();

    assert!(
        matches!(
            &error,
            DbError::Pragma {
                pragma: "journal_mode",
                expected: "wal",
                actual,
            } if actual == "memory"
        ),
        "{error:?}"
    );
}

#[test]
fn the_database_id_is_a_random_uuid_v4_stored_as_a_sixteen_byte_blob() {
    let (_dir, first_path) = temp_db();
    let (_other, second_path) = temp_db();

    let first = Db::open(&first_path, SystemClock).unwrap().info().unwrap();
    let second = Db::open(&second_path, SystemClock).unwrap().info().unwrap();

    assert_ne!(first.id, second.id);
    let bytes = first.id.as_bytes();
    assert_eq!(bytes[6] >> 4, 4, "versão 4");
    assert_eq!(bytes[8] >> 6, 0b10, "variante RFC 4122");
    let (kind, length, stored): (String, i64, Vec<u8>) = raw(&first_path)
        .query_row(
            "SELECT typeof(id), length(id), id FROM database",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!((kind.as_str(), length), ("blob", 16));
    assert_eq!(stored, bytes.to_vec());
}

#[test]
fn instants_are_integer_milliseconds_since_the_unix_epoch_in_utc() {
    let (_dir, path) = temp_db();

    let info = Db::open(&path, FixedClock::at(CREATED_AT))
        .unwrap()
        .info()
        .unwrap();

    assert_eq!(info.created_at, CREATED_AT);
    let conn = raw(&path);
    let (kind, created_at): (String, i64) = conn
        .query_row(
            "SELECT typeof(created_at), created_at FROM database",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (kind.as_str(), created_at),
        ("integer", CREATED_AT.as_millis())
    );
    let applied_at: i64 = conn
        .query_row("SELECT applied_at FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(applied_at, CREATED_AT.as_millis());
}

#[test]
fn a_database_at_an_earlier_version_migrates_forward_and_keeps_what_it_had() {
    assert_upgrade_from(1);
    assert_upgrade_from(13);
    assert_upgrade_from(MIGRATIONS.len() - 1);
}

fn assert_upgrade_from(before: usize) {
    let (_dir, path) = temp_db();
    let previous = &MIGRATIONS[before - 1];
    {
        let conn = raw(&path);
        for migration in &MIGRATIONS[..before] {
            conn.execute_batch(migration.sql).unwrap();
            conn.execute(
                "INSERT INTO schema_migrations (version, name, applied_at) VALUES (?1, ?2, 1)",
                rusqlite::params![migration.version, migration.name],
            )
            .unwrap();
        }
        conn.execute(
            "INSERT INTO database (singleton, id, created_at) VALUES (1, ?1, ?2)",
            rusqlite::params![
                trama_core::DatabaseId::new().as_bytes(),
                CREATED_AT.as_millis()
            ],
        )
        .unwrap();
        conn.pragma_update(None, "user_version", previous.version)
            .unwrap();
    }
    let stored_id: Vec<u8> = raw(&path)
        .query_row("SELECT id FROM database", [], |row| row.get(0))
        .unwrap();

    let info = Db::open(&path, SystemClock).unwrap().info().unwrap();

    assert!(SCHEMA_VERSION > previous.version);
    assert_eq!(info.schema_version, SCHEMA_VERSION);
    assert_eq!(info.id.as_bytes().to_vec(), stored_id);
    assert_eq!(info.created_at, CREATED_AT);
    let applied: u32 = raw(&path)
        .query_row("SELECT count(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(applied as usize, MIGRATIONS.len());
}

#[test]
fn a_database_opens_and_migrates_from_every_intermediate_version() {
    for before in 1..SCHEMA_VERSION {
        let (_dir, path) = temp_db();
        {
            let conn = raw(&path);
            for migration in &MIGRATIONS[..usize::try_from(before).unwrap()] {
                conn.execute_batch(migration.sql).unwrap();
            }
            conn.pragma_update(None, "user_version", before).unwrap();
        }

        let db = Db::open(&path, FixedClock::at(CREATED_AT)).unwrap();

        assert_eq!(
            db.info().unwrap().schema_version,
            SCHEMA_VERSION,
            "da versão {before}"
        );
    }
}
