//! Leitura dos valores gravados nas colunas: o que não é um valor conhecido vira
//! [`DbError::UnknownValue`].

use std::str::FromStr;

use trama_core::UnknownName;

use crate::DbError;

/// O erro de um valor gravado em `column` que o Trama não reconhece.
pub(crate) fn unknown(column: &'static str, value: impl ToString) -> DbError {
    DbError::UnknownValue {
        column,
        value: value.to_string(),
    }
}

/// Um contador gravado em `column`; um valor negativo é desconhecido.
pub(crate) fn non_negative(column: &'static str, value: i64) -> Result<u64, DbError> {
    u64::try_from(value).map_err(|_| unknown(column, value))
}

/// Um contador como INTEGER da SQLite; acima de `i64::MAX`, fica em `i64::MAX`.
pub(crate) fn saturated(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Um valor gravado pelo nome em `column`.
pub(crate) fn parse<T: FromStr<Err = UnknownName>>(
    column: &'static str,
    text: &str,
) -> Result<T, DbError> {
    text.parse().map_err(|_| unknown(column, text))
}
