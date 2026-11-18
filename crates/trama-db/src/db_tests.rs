// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use rusqlite::ErrorCode;
use trama_core::FixedClock;

use super::*;

#[test]
fn write_reserves_the_database_before_the_first_statement() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trama.db");
    let mut db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();

    db.write(|_tx, _clock| {
        // Nada foi escrito ainda: só um BEGIN IMMEDIATE já segura a escrita.
        let other = Connection::open(&path).unwrap();
        other.busy_timeout(Duration::ZERO).unwrap();
        let error = other.execute_batch("BEGIN IMMEDIATE").unwrap_err();
        assert_eq!(error.sqlite_error_code(), Some(ErrorCode::DatabaseBusy));
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_read_sees_one_instant_of_the_database_even_if_another_connection_writes_meanwhile() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trama.db");
    let db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();
    let count = |conn: &Connection| -> rusqlite::Result<i64> {
        conn.query_row("SELECT count(*) FROM workspaces", [], |row| row.get(0))
    };

    let seen = db
        .read(|tx| {
            let before = count(tx)?;
            Connection::open(&path)
                .unwrap()
                .execute(
                    "INSERT INTO workspaces (id, name, created_at, last_opened_at)
                     VALUES (?1, 'outro', 0, 0)",
                    [trama_core::WorkspaceId::new().as_bytes()],
                )
                .unwrap();
            Ok((before, count(tx)?))
        })
        .unwrap();

    assert_eq!(seen, (0, 0));
    assert_eq!(count(&db.conn).unwrap(), 1);
}

#[test]
fn a_failed_write_keeps_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("trama.db");
    let mut db = Db::open(&path, FixedClock::at(Timestamp::from_millis(0))).unwrap();
    let before = db.info().unwrap();

    let result: Result<(), DbError> = db.write(|tx, _clock| {
        tx.execute("DELETE FROM database", [])?;
        Err(DbError::Pragma {
            pragma: "test",
            expected: "rollback",
            actual: "error".to_owned(),
        })
    });

    assert!(result.is_err());
    assert_eq!(db.info().unwrap(), before);
}
