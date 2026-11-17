//! O conteúdo das mensagens em JSON versionado: gravado na versão atual, evoluído na leitura e
//! regravado nela (D19).

use rusqlite::params;
use trama_core::evolution::{self, Decoded};
use trama_core::{ContentBlock, MessageContent};

use crate::{Db, DbError};

/// Um conteúdo que evoluiu na leitura e vai ser regravado na versão atual.
pub(crate) struct Evolved {
    /// O id da linha.
    pub(crate) id: [u8; 16],
    /// A versão em que a linha estava.
    pub(crate) from: u32,
    /// Os blocos, já na versão atual.
    pub(crate) blocks: Vec<ContentBlock>,
}

/// Os blocos em JSON na versão atual do formato, com essa versão.
pub(crate) fn encode(blocks: &[ContentBlock]) -> Result<(u32, String), DbError> {
    Ok(evolution::encode(&MessageContent {
        blocks: blocks.to_vec(),
    })?)
}

/// Os blocos gravados na versão `version`, evoluídos até a versão atual.
pub(crate) fn decode(version: u32, json: &str) -> Result<Decoded<Vec<ContentBlock>>, DbError> {
    let decoded = evolution::decode::<MessageContent>(version, json)?;
    Ok(Decoded {
        value: decoded.value.blocks,
        evolved_from: decoded.evolved_from,
    })
}

/// Regrava na versão atual, numa transação própria, os conteúdos de `table` que evoluíram na
/// leitura.
///
/// Uma linha só muda se ainda estiver na versão lida, para não sobrescrever outra leitura que já a
/// regravou. Pela D29, a `mutation_version` da thread não sobe e não é conferida: o conteúdo
/// lógico continua o mesmo, e subir a versão numa leitura faria escritas concorrentes caírem em
/// conflito à toa.
pub(crate) fn rewrite(db: &Db, table: &'static str, evolved: &[Evolved]) -> Result<(), DbError> {
    if evolved.is_empty() {
        return Ok(());
    }
    db.rewrite(|tx| {
        let mut statement = tx.prepare(&format!(
            "UPDATE {table} SET content_json = ?2, content_version = ?3
             WHERE id = ?1 AND content_version = ?4"
        ))?;
        for row in evolved {
            let (version, json) = encode(&row.blocks)?;
            statement.execute(params![row.id, json, version, row.from])?;
        }
        Ok(())
    })
}
