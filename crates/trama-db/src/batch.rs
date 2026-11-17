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
