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
pub(crate) fn count(column: &'static str, value: i64) -> Result<u64, DbError> {
    u64::try_from(value).map_err(|_| unknown(column, value))
}

/// Um valor gravado pelo nome em `column`.
pub(crate) fn parse<T: FromStr<Err = UnknownName>>(
    column: &'static str,
    text: &str,
) -> Result<T, DbError> {
    text.parse().map_err(|_| unknown(column, text))
}
