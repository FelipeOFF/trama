// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn versions_start_at_one_and_have_no_gaps() {
    for (index, migration) in MIGRATIONS.iter().enumerate() {
        assert_eq!(migration.version as usize, index + 1, "{}", migration.name);
    }
    assert_eq!(SCHEMA_VERSION as usize, MIGRATIONS.len());
}

#[test]
fn version_73_opens_again_after_the_default_effort_table_changed_shape() {
    let mut db = Connection::open_in_memory().unwrap();
    let clock = trama_core::SystemClock;
    for migration in &MIGRATIONS[..72] {
        apply_one(&mut db, &clock, migration).unwrap();
    }
    db.execute_batch(
        "CREATE TABLE thread_model_default_efforts (thread_id BLOB PRIMARY KEY, effort TEXT);
         INSERT INTO thread_model_default_efforts VALUES (X'01', 'high');
         INSERT INTO schema_migrations (version, name, applied_at)
            VALUES (73, 'thread_model_default_effort', 0);
         PRAGMA user_version = 73;",
    )
    .unwrap();

    assert_eq!(apply(&mut db, &clock).unwrap(), SCHEMA_VERSION);
    assert_eq!(apply(&mut db, &clock).unwrap(), SCHEMA_VERSION);
    let levels: i64 = db
        .query_row("SELECT count(*) FROM thread_model_efforts", [], |row| {
            row.get(0)
        })
        .unwrap();
    let old_level: String = db
        .query_row(
            "SELECT effort FROM thread_model_default_efforts",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(levels, 0);
    assert_eq!(old_level, "high");
}
