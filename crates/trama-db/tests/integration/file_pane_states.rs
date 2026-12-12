//! The file pane's state is added to existing databases and follows the lifetime of its thread.

#![allow(clippy::unwrap_used)]

use rusqlite::Connection;
use trama_db::DbError;

use crate::common::env;

#[test]
fn the_migration_leaves_existing_threads_intact_and_their_panes_independent() {
    let mut env = env();
    let first = env.thread();
    let second = env.thread();
    let path = env.db_path();
    Connection::open(&path)
        .unwrap()
        .execute_batch(
            "ALTER TABLE request_usage DROP COLUMN metered_api;
             DROP TABLE file_pane_states;
             DELETE FROM schema_migrations WHERE version >= 64;
             PRAGMA user_version = 63;",
        )
        .unwrap();

    env.reopen();
    assert_eq!(env.db.thread(first.id).unwrap(), first);
    assert_eq!(env.db.thread(second.id).unwrap(), second);
    assert_eq!(env.db.file_pane_state(first.id).unwrap(), None);
    env.db.set_file_pane_state(first.id, Some("first")).unwrap();
    env.db
        .set_file_pane_state(second.id, Some("second"))
        .unwrap();
    env.reopen();
    assert_eq!(
        env.db.file_pane_state(first.id).unwrap().as_deref(),
        Some("first")
    );
    env.db.set_file_pane_state(first.id, None).unwrap();
    assert_eq!(env.db.file_pane_state(first.id).unwrap(), None);
    env.db
        .set_file_pane_state(first.id, Some("first again"))
        .unwrap();
    env.db.delete_thread(first.id).unwrap();
    assert!(matches!(
        env.db.set_file_pane_state(first.id, Some("late write")),
        Err(DbError::NotFound { .. })
    ));
    assert_eq!(
        env.db.file_pane_state(second.id).unwrap().as_deref(),
        Some("second")
    );
    let rows: i64 = Connection::open(path)
        .unwrap()
        .query_row("SELECT count(*) FROM file_pane_states", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(rows, 1, "deleting the thread removed its saved pane");
}
