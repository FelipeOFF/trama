//! Escrita em lote: um statement por bloco de linhas, nunca um por linha.

use rusqlite::{ToSql, Transaction};

use crate::DbError;

/// O máximo de parâmetros que a SQLite embarcada aceita num statement.
pub(crate) const MAX_PARAMETERS: usize = 32_766;

/// Insere as linhas em `table`, muitas por `INSERT`. `tail` vem depois do `VALUES`, como um
/// `ON CONFLICT`.
pub(crate) fn insert<const N: usize>(
    tx: &Transaction<'_>,
    table: &str,
    columns: [&str; N],
    tail: &str,
    rows: &[[&dyn ToSql; N]],
) -> Result<(), DbError> {
    let row = format!("({})", ["?"; N].join(", "));
    let columns = columns.join(", ");
    for chunk in rows.chunks(MAX_PARAMETERS / N) {
        let values = vec![row.as_str(); chunk.len()].join(", ");
        let parameters: Vec<&dyn ToSql> = chunk.iter().flatten().copied().collect();
        tx.execute(
            &format!("INSERT INTO {table} ({columns}) VALUES {values} {tail}"),
            parameters.as_slice(),
        )?;
    }
    Ok(())
}

/// Apaga de `table` as linhas em que `scope` é `owner` e `column` é um dos `values`.
pub(crate) fn delete(
    tx: &Transaction<'_>,
    table: &str,
    (scope, owner): (&str, &dyn ToSql),
    column: &str,
    values: &[&dyn ToSql],
) -> Result<(), DbError> {
    for chunk in values.chunks(MAX_PARAMETERS - 1) {
        let list = vec!["?"; chunk.len()].join(", ");
        let parameters: Vec<&dyn ToSql> = std::iter::once(owner)
            .chain(chunk.iter().copied())
            .collect();
        tx.execute(
            &format!("DELETE FROM {table} WHERE {scope} = ? AND {column} IN ({list})"),
            parameters.as_slice(),
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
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
}
