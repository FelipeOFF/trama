//! Leitura e escrita em lote: um statement por bloco de linhas ou de valores, nunca um por linha.

use rusqlite::{Connection, Row, ToSql, Transaction};

use crate::DbError;

/// O máximo de parâmetros que a SQLite embarcada aceita num statement.
pub(crate) const MAX_PARAMETERS: usize = 32_766;

/// A consulta com `{list}` trocado por `count` marcadores.
fn with_list(query: &str, count: usize) -> String {
    query.replace("{list}", &vec!["?"; count].join(", "))
}

/// Roda a consulta uma vez por bloco de `values`, com `{list}` trocado pelos marcadores do bloco,
/// e junta as linhas. Os parâmetros de `fixed` vêm antes dos do bloco, na ordem dos marcadores.
pub(crate) fn select<T>(
    conn: &Connection,
    query: &str,
    fixed: &[&dyn ToSql],
    values: &[&dyn ToSql],
    mut row: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, DbError> {
    let mut found = Vec::new();
    for chunk in values.chunks(MAX_PARAMETERS - fixed.len()) {
        let mut statement = conn.prepare(&with_list(query, chunk.len()))?;
        let parameters: Vec<&dyn ToSql> = fixed.iter().chain(chunk).copied().collect();
        for item in statement.query_map(parameters.as_slice(), &mut row)? {
            found.push(item?);
        }
    }
    Ok(found)
}

/// Executa o statement uma vez por bloco de `values`, com `{list}` trocado pelos marcadores do
/// bloco. Os parâmetros de `fixed` vêm antes dos do bloco, na ordem dos marcadores.
pub(crate) fn execute(
    tx: &Transaction<'_>,
    query: &str,
    fixed: &[&dyn ToSql],
    values: &[&dyn ToSql],
) -> Result<(), DbError> {
    for chunk in values.chunks(MAX_PARAMETERS - fixed.len()) {
        let parameters: Vec<&dyn ToSql> = fixed.iter().chain(chunk).copied().collect();
        tx.execute(&with_list(query, chunk.len()), parameters.as_slice())?;
    }
    Ok(())
}

/// Executa o statement uma vez por bloco de linhas, com `{rows}` trocado por `(?, …), …`: um
/// `INSERT … VALUES {rows}` ou um `UPDATE … FROM (VALUES {rows})`, em que as colunas das linhas
/// se chamam `column1`, `column2` e assim por diante.
pub(crate) fn rows<const N: usize>(
    tx: &Transaction<'_>,
    query: &str,
    rows: &[[&dyn ToSql; N]],
) -> Result<(), DbError> {
    let row = format!("({})", ["?"; N].join(", "));
    for chunk in rows.chunks(MAX_PARAMETERS / N) {
        let values = vec![row.as_str(); chunk.len()].join(", ");
        let parameters: Vec<&dyn ToSql> = chunk.iter().flatten().copied().collect();
        tx.execute(&query.replace("{rows}", &values), parameters.as_slice())?;
    }
    Ok(())
}

/// Insere as linhas em `table`, muitas por `INSERT`. `tail` vem depois do `VALUES`, como um
/// `ON CONFLICT`.
pub(crate) fn insert<const N: usize>(
    tx: &Transaction<'_>,
    table: &str,
    columns: [&str; N],
    tail: &str,
    rows: &[[&dyn ToSql; N]],
) -> Result<(), DbError> {
    let columns = columns.join(", ");
    self::rows(
        tx,
        &format!("INSERT INTO {table} ({columns}) VALUES {{rows}} {tail}"),
        rows,
    )
}

/// Apaga de `table` as linhas em que `scope` é `owner` e `column` é um dos `values`.
pub(crate) fn delete(
    tx: &Transaction<'_>,
    table: &str,
    (scope, owner): (&str, &dyn ToSql),
    column: &str,
    values: &[&dyn ToSql],
) -> Result<(), DbError> {
    execute(
        tx,
        &format!("DELETE FROM {table} WHERE {scope} = ? AND {column} IN ({{list}})"),
        &[owner],
        values,
    )
}

#[cfg(test)]
#[path = "batch_tests.rs"]
mod tests;
