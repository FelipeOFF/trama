//! Arquivar uma linha do tempo, que deixa de segurar a compactação, e compactar a árvore num
//! epoch novo.

use rusqlite::{Connection, OptionalExtension, params};
use trama_core::{CheckoutId, Timeline, TimelineId};

use crate::{Db, DbError, trees};

/// Se uma linha do tempo pode ser arquivada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArchiveAvailability {
    /// A linha do tempo pode sair das vivas.
    Available,
    /// A linha do tempo não pode ser arquivada; quem mostra a ação a desabilita com o motivo.
    Unavailable(ArchiveUnavailable),
}

/// Por que uma linha do tempo não pode ser arquivada.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ArchiveUnavailable {
    /// A linha do tempo está montada num checkout, que a mostra no disco.
    #[error("a linha do tempo {timeline} está montada no checkout {checkout}")]
    Mounted {
        /// A linha do tempo pedida.
        timeline: TimelineId,
        /// O checkout mais antigo que a monta.
        checkout: CheckoutId,
    },
}

/// Por que a linha do tempo não pode ser arquivada; `None` quando pode. A consulta e a ação
/// decidem por esta função.
fn decide_archive(
    conn: &Connection,
    timeline: TimelineId,
) -> Result<Option<ArchiveUnavailable>, DbError> {
    trees::timeline(conn, timeline)?;
    let checkout: Option<Vec<u8>> = conn
        .query_row(
            "SELECT mounts.checkout_id FROM mounts
             JOIN checkouts ON checkouts.id = mounts.checkout_id
             WHERE mounts.timeline_id = ?1
             ORDER BY checkouts.created_at, checkouts.rowid LIMIT 1",
            [timeline.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    checkout
        .map(|checkout| {
            Ok(ArchiveUnavailable::Mounted {
                timeline,
                checkout: CheckoutId::from_bytes(&checkout)?,
            })
        })
        .transpose()
}

impl Db {
    /// Se a linha do tempo pode ser arquivada, sem gravar nada.
    ///
    /// Uma linha do tempo montada em algum checkout não pode: ela está em uso num diretório.
    pub fn archive_availability(
        &self,
        timeline: TimelineId,
    ) -> Result<ArchiveAvailability, DbError> {
        self.read(|tx| {
            Ok(match decide_archive(tx, timeline)? {
                Some(reason) => ArchiveAvailability::Unavailable(reason),
                None => ArchiveAvailability::Available,
            })
        })
    }

    /// Arquiva a linha do tempo: ela sai das linhas do tempo vivas e deixa de segurar a
    /// compactação, que a descarta. Devolve a linha do tempo arquivada.
    ///
    /// Faz o que [`Db::archive_availability`] diz: com a linha do tempo montada, não grava nada e
    /// devolve o mesmo motivo.
    pub fn archive_timeline(&mut self, timeline: TimelineId) -> Result<Timeline, DbError> {
        self.write(|tx, _clock| {
            if let Some(reason) = decide_archive(tx, timeline)? {
                return Err(reason.into());
            }
            tx.execute(
                "UPDATE timelines SET archived = 1 WHERE id = ?1",
                params![timeline.as_bytes()],
            )?;
            trees::timeline(tx, timeline)
        })
    }
}
