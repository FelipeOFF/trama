//! O conteúdo das mensagens em JSON versionado: gravado na versão atual, evoluído na leitura e
//! regravado nela (D19).

use rusqlite::{ToSql, params_from_iter};
use trama_core::evolution::{self, Decoded};
use trama_core::{ContentBlock, MessageContent};

use crate::{Db, DbError};

/// Um conteúdo que evoluiu na leitura e vai ser regravado na versão atual.
pub struct Evolved {
    pub(crate) id: [u8; 16],
    /// A versão em que a linha estava.
    pub(crate) from: u32,
    /// Os blocos, já na versão atual.
    pub(crate) blocks: Vec<ContentBlock>,
}

impl Evolved {
    /// O conteúdo da linha `id` para regravar, se ele evoluiu na leitura.
    #[allow(
        clippy::single_option_map,
        reason = "A fábrica centraliza a cópia do conteúdo somente quando ele evoluiu."
    )]
    pub(crate) fn of(
        id: &[u8; 16],
        evolved_from: Option<u32>,
        blocks: &[ContentBlock],
    ) -> Option<Self> {
        evolved_from.map(|from| Self {
            id: *id,
            from,
            blocks: blocks.to_vec(),
        })
    }
}

/// Os blocos em JSON na versão atual do formato, com essa versão.
pub fn encode(blocks: &[ContentBlock]) -> Result<(u32, String), DbError> {
    Ok(evolution::encode(&MessageContent {
        blocks: blocks.to_vec(),
    })?)
}

/// Os blocos gravados na versão `version`, evoluídos até a versão atual.
pub fn decode(version: u32, json: &str) -> Result<Decoded<Vec<ContentBlock>>, DbError> {
    let decoded = evolution::decode::<MessageContent>(version, json)?;
    Ok(Decoded {
        value: decoded.value.blocks,
        evolved_from: decoded.evolved_from,
    })
}

/// Quantas linhas cabem num `UPDATE` da regravação: com 4 parâmetros por linha, o lote fica longe
/// do limite de parâmetros da `SQLite`.
const REWRITE_BATCH: usize = 1_000;

/// Regrava na versão atual, numa transação própria, os conteúdos de `table` que evoluíram na
/// leitura, com um `UPDATE … FROM (VALUES …)` por lote de linhas.
///
/// Uma linha só muda se ainda estiver na versão lida, para não sobrescrever outra leitura que já a
/// regravou. Pela D29, a `mutation_version` da thread não sobe e não é conferida: o conteúdo
/// lógico continua o mesmo, e subir a versão numa leitura faria escritas concorrentes caírem em
/// conflito à toa.
pub fn rewrite(db: &Db, table: &'static str, evolved: &[Evolved]) -> Result<(), DbError> {
    if evolved.is_empty() {
        return Ok(());
    }
    let encoded = evolved
        .iter()
        .map(|row| encode(&row.blocks))
        .collect::<Result<Vec<_>, _>>()?;
    let rows: Vec<_> = evolved.iter().zip(&encoded).collect();
    db.rewrite(|tx| {
        for batch in rows.chunks(REWRITE_BATCH) {
            let values = vec!["(?, ?, ?, ?)"; batch.len()].join(", ");
            let params: Vec<&dyn ToSql> = batch
                .iter()
                .flat_map(|(row, (version, json))| {
                    [&row.id as &dyn ToSql, json, version, &row.from]
                })
                .collect();
            tx.execute(
                &format!(
                    "UPDATE {table}
                     SET content_json = evolved.column2, content_version = evolved.column3
                     FROM (VALUES {values}) AS evolved
                     WHERE {table}.id = evolved.column1
                     AND {table}.content_version = evolved.column4"
                ),
                params_from_iter(params),
            )?;
        }
        Ok(())
    })
}
