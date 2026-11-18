// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use rusqlite::Connection;

use super::*;

#[test]
fn more_rows_than_one_statement_holds_are_inserted_and_deleted_in_blocks() {
    let mut conn = Connection::open_in_memory().unwrap();
    conn.execute_batch(
        "CREATE TABLE t (owner INTEGER, key INTEGER, value TEXT, PRIMARY KEY (owner, key))",
    )
    .unwrap();
    let tx = conn.transaction().unwrap();
    let keys: Vec<i64> = (0..40_000).collect();
    let value = "v".to_owned();
    let rows: Vec<[&dyn ToSql; 3]> = keys
        .iter()
        .map(|key| [&1 as &dyn ToSql, key, &value])
        .collect();

    insert(&tx, "t", ["owner", "key", "value"], "", &rows).unwrap();
    let gone: Vec<&dyn ToSql> = keys[..39_000].iter().map(|key| key as &dyn ToSql).collect();
    delete(&tx, "t", ("owner", &1), "key", &gone).unwrap();
    // Outro dono, mesmas chaves: o delete não toca.
    let other: Vec<[&dyn ToSql; 3]> = keys[..10]
        .iter()
        .map(|key| [&2 as &dyn ToSql, key, &value])
        .collect();
    insert(&tx, "t", ["owner", "key", "value"], "", &other).unwrap();
    delete(&tx, "t", ("owner", &1), "key", &gone[..10]).unwrap();

    let count = |owner: i64| -> i64 {
        tx.query_row("SELECT count(*) FROM t WHERE owner = ?1", [owner], |row| {
            row.get(0)
        })
        .unwrap()
    };
    assert_eq!((count(1), count(2)), (1_000, 10));
}
