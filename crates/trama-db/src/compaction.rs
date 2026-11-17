//! Arquivar uma linha do tempo, que deixa de segurar a compactação, e compactar a árvore num
//! epoch novo.

use rusqlite::{Connection, OptionalExtension, params};
use trama_core::{CheckoutId, Timeline, TimelineId, TreeId};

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

/// Se a árvore pode ser compactada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactAvailability {
    /// A compactação pode rodar.
    Available,
    /// A compactação não pode rodar agora; quem mostra a ação a desabilita com o motivo.
    Unavailable(CompactUnavailable),
}

/// Por que uma árvore não pode ser compactada.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CompactUnavailable {
    /// A árvore já trocou pacote de mudanças com outra instância. Sem quem arbitre o corte, a
    /// outra instância poderia mandar mudanças do epoch descartado.
    #[error("a árvore {tree} já trocou pacote de mudanças com outra instância")]
    Shared {
        /// A árvore pedida.
        tree: TreeId,
    },
    /// Todas as linhas do tempo da árvore estão arquivadas: não há estado atual para guardar.
    #[error("a árvore {tree} não tem linha do tempo viva")]
    NoLiveTimeline {
        /// A árvore pedida.
        tree: TreeId,
    },
    /// Há linhas do tempo vivas em estados diferentes; a compactação espera que elas sejam
    /// mescladas ou arquivadas.
    #[error("a árvore {tree} tem linhas do tempo vivas em estados diferentes")]
    Diverged {
        /// A árvore pedida.
        tree: TreeId,
        /// A linha do tempo viva mais antiga, com o estado contra o qual as outras são comparadas.
        reference: TimelineId,
        /// As linhas do tempo vivas num estado diferente do de `reference`, da mais antiga para a
        /// mais nova.
        diverged: Vec<TimelineId>,
    },
}

/// Por que a árvore não pode ser compactada; `None` quando pode. A consulta e a ação decidem por
/// esta função.
fn decide_compact(conn: &Connection, tree: TreeId) -> Result<Option<CompactUnavailable>, DbError> {
    let shared: bool = conn
        .query_row(
            "SELECT shared FROM trees WHERE id = ?1",
            [tree.as_bytes()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "árvore",
            id: tree.to_string(),
        })?;
    if shared {
        return Ok(Some(CompactUnavailable::Shared { tree }));
    }
    let live: Vec<Timeline> = trees::timelines_of(conn, tree)?
        .into_iter()
        .filter(|timeline| !timeline.archived)
        .collect();
    let Some((reference, others)) = live.split_first() else {
        return Ok(Some(CompactUnavailable::NoLiveTimeline { tree }));
    };
    let document = trees::load(conn, tree, trees::actor(conn)?)?;
    let state = trees::heads(conn, reference.id)?;
    let mut diverged = Vec::new();
    for timeline in others {
        if !document.same_state(&state, &trees::heads(conn, timeline.id)?)? {
            diverged.push(timeline.id);
        }
    }
    if diverged.is_empty() {
        return Ok(None);
    }
    Ok(Some(CompactUnavailable::Diverged {
        tree,
        reference: reference.id,
        diverged,
    }))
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
    /// Se a árvore pode ser compactada, sem gravar nada.
    ///
    /// A compactação só roda quando todas as linhas do tempo vivas da árvore estão no mesmo estado
    /// e a árvore nunca trocou pacote de mudanças com outra instância.
    pub fn compact_availability(&self, tree: TreeId) -> Result<CompactAvailability, DbError> {
        self.read(|tx| {
            Ok(match decide_compact(tx, tree)? {
                Some(reason) => CompactAvailability::Unavailable(reason),
                None => CompactAvailability::Available,
            })
        })
    }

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
