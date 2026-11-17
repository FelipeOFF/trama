//! Arquivar uma linha do tempo, que deixa de segurar a compactação, e compactar a árvore num
//! epoch novo.

use std::collections::HashSet;

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params};
use trama_core::{CheckoutId, Timeline, TimelineId, TreeId};
use trama_sync::{Content, ContentHash, Heads};

use crate::{Db, DbError, batch, stored, trees};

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
    /// O disco de um checkout que monta uma linha do tempo da árvore ainda não tem o estado dela,
    /// como depois de um merge num checkout sem escrita. A importação desse disco parte do estado
    /// que ele reflete, que a compactação descartaria; um sync depois que o diretório aceitar
    /// escrita libera a compactação.
    #[error("o disco do checkout {checkout} ainda não tem o estado da linha do tempo montada nele")]
    DiskBehind {
        /// A árvore pedida.
        tree: TreeId,
        /// O checkout mais antigo cujo disco ficou para trás.
        checkout: CheckoutId,
    },
}

/// A árvore pronta para compactar: o documento e o estado em que todas as linhas do tempo vivas
/// estão.
struct Ready {
    document: trama_sync::Tree,
    state: Heads,
    epoch: u64,
}

/// A árvore pronta para compactar ou o motivo de não poder. A consulta e a ação decidem por esta
/// função.
fn decide_compact(
    conn: &Connection,
    tree: TreeId,
) -> Result<Result<Ready, CompactUnavailable>, DbError> {
    let (shared, epoch): (bool, i64) = conn
        .query_row(
            "SELECT shared, epoch FROM trees WHERE id = ?1",
            [tree.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "árvore",
            id: tree.to_string(),
        })?;
    if shared {
        return Ok(Err(CompactUnavailable::Shared { tree }));
    }
    let live: Vec<(Timeline, Heads)> = trees::timelines_with_heads(conn, tree)?
        .into_iter()
        .filter(|(timeline, _)| !timeline.archived)
        .collect();
    let Some(((reference, state), others)) = live.split_first() else {
        return Ok(Err(CompactUnavailable::NoLiveTimeline { tree }));
    };
    let document = trees::load(conn, tree, trees::actor(conn)?)?;
    let mut diverged = Vec::new();
    for (timeline, heads) in others {
        if !document.same_state(state, heads)? {
            diverged.push(timeline.id);
        }
    }
    if !diverged.is_empty() {
        return Ok(Err(CompactUnavailable::Diverged {
            tree,
            reference: reference.id,
            diverged,
        }));
    }
    for disk in live_disks(conn, tree)? {
        if disk.behind || !document.same_state(&disk.heads, state)? {
            return Ok(Err(CompactUnavailable::DiskBehind {
                tree,
                checkout: disk.checkout,
            }));
        }
    }
    Ok(Ok(Ready {
        document,
        state: state.clone(),
        epoch: stored::non_negative("trees.epoch", epoch)?,
    }))
}

/// O disco de um checkout que monta uma linha do tempo viva da árvore.
struct Disk {
    checkout: CheckoutId,
    /// Os heads que o disco reflete.
    heads: Heads,
    /// Se a escrita deixou algum arquivo do disco atrás desses heads.
    behind: bool,
}

/// O disco de cada checkout que monta uma linha do tempo viva da árvore, pela ordem das linhas do
/// tempo e, em cada uma, do checkout mais antigo para o mais novo; uma leitura só.
fn live_disks(conn: &Connection, tree: TreeId) -> Result<Vec<Disk>, DbError> {
    let mut statement = conn.prepare(
        "SELECT mounts.checkout_id, mounts.disk_heads,
                EXISTS (SELECT 1 FROM mount_files_behind
                        WHERE mount_files_behind.checkout_id = mounts.checkout_id)
         FROM mounts JOIN timelines ON timelines.id = mounts.timeline_id
         WHERE timelines.tree_id = ?1 AND timelines.archived = 0
         ORDER BY timelines.created_at, timelines.rowid, mounts.created_at, mounts.rowid",
    )?;
    let rows = statement.query_map([tree.as_bytes()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    rows.map(|row| {
        let (checkout, heads, behind) = row?;
        Ok(Disk {
            checkout: CheckoutId::from_bytes(&checkout)?,
            heads: Heads::from_bytes(&heads)?,
            behind,
        })
    })
    .collect()
}

/// Troca o histórico da árvore pelo epoch seguinte, com o estado das linhas do tempo vivas, que
/// passam a apontar para ele, como os heads que o disco de cada montagem reflete. Descarta as
/// linhas do tempo arquivadas, as mudanças do epoch anterior e os blobs que o estado não usa. O
/// disco e os índices das montagens não mudam: o epoch mantém os ids dos arquivos.
fn compact(tx: &Transaction<'_>, tree: TreeId, ready: Ready) -> Result<(), DbError> {
    let epoch = ready.epoch + 1;
    let commit = ready.document.compact(&ready.state, tree, epoch)?;
    let owner = tree.as_bytes();
    tx.execute("DELETE FROM tree_changes WHERE tree_id = ?1", [owner])?;
    trees::insert_changes(tx, tree, std::slice::from_ref(&commit.change))?;
    tx.execute(
        "UPDATE timelines SET heads = ?2 WHERE tree_id = ?1 AND archived = 0",
        params![owner, commit.heads.to_bytes()],
    )?;
    // O disco das montagens reflete o mesmo estado, que agora é o epoch novo.
    tx.execute(
        "UPDATE mounts SET disk_heads = ?2
         WHERE timeline_id IN (SELECT id FROM timelines WHERE tree_id = ?1)",
        params![owner, commit.heads.to_bytes()],
    )?;
    tx.execute(
        "DELETE FROM mount_files_behind WHERE checkout_id IN (
             SELECT mounts.checkout_id FROM mounts
             JOIN timelines ON timelines.id = mounts.timeline_id
             WHERE timelines.tree_id = ?1)",
        [owner],
    )?;
    tx.execute(
        "DELETE FROM timelines WHERE tree_id = ?1 AND archived = 1",
        [owner],
    )?;
    tx.execute(
        "UPDATE trees SET epoch = ?2 WHERE id = ?1",
        params![owner, stored::saturated(epoch)],
    )?;
    let used: HashSet<ContentHash> = ready
        .document
        .files(&ready.state)?
        .into_iter()
        .filter_map(|file| match file.content {
            Content::Binary(hash) => Some(hash),
            _ => None,
        })
        .collect();
    let unused: Vec<ContentHash> = trees::blob_hashes(tx, tree)?
        .into_iter()
        .filter(|hash| !used.contains(hash))
        .collect();
    let unused: Vec<&dyn ToSql> = unused
        .iter()
        .map(|hash| hash.as_bytes() as &dyn ToSql)
        .collect();
    batch::delete(tx, "blobs", ("tree_id", owner), "hash", &unused)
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
    /// A compactação só roda quando todas as linhas do tempo vivas da árvore estão no mesmo estado,
    /// o disco dos checkouts que as montam também, e a árvore nunca trocou pacote de mudanças com
    /// outra instância.
    pub fn compact_availability(&self, tree: TreeId) -> Result<CompactAvailability, DbError> {
        self.read(|tx| {
            Ok(match decide_compact(tx, tree)? {
                Ok(_) => CompactAvailability::Available,
                Err(reason) => CompactAvailability::Unavailable(reason),
            })
        })
    }

    /// Compacta a árvore: o estado das linhas do tempo vivas vira um epoch novo, e o histórico
    /// anterior, as linhas do tempo arquivadas e os blobs que o estado não usa são descartados.
    /// Devolve a árvore com o epoch novo.
    ///
    /// O epoch é determinístico: duas árvores com o mesmo id, o mesmo epoch e o mesmo estado geram
    /// os mesmos bytes. O conteúdo das linhas do tempo vivas e o disco dos checkouts não mudam.
    ///
    /// Faz o que [`Db::compact_availability`] diz: sem poder rodar, não grava nada e devolve o
    /// mesmo motivo.
    pub fn compact_tree(&mut self, tree: TreeId) -> Result<trama_core::Tree, DbError> {
        self.write(|tx, _clock| {
            let ready = decide_compact(tx, tree)??;
            compact(tx, tree, ready)?;
            trees::tree(tx, tree)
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

#[cfg(test)]
mod tests {
    use std::fs;

    use trama_core::{FixedClock, Timestamp};

    use super::*;

    fn count(db: &Db, table: &str, tree: TreeId) -> i64 {
        db.conn
            .query_row(
                &format!("SELECT count(*) FROM {table} WHERE tree_id = ?1"),
                [tree.as_bytes()],
                |row| row.get(0),
            )
            .unwrap()
    }

    // O descarte só aparece no espaço gravado; a API pública ainda não lista as mudanças.
    #[test]
    fn compacting_keeps_only_the_epoch_change_and_the_blobs_of_the_state() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("projeto");
        fs::create_dir(&root).unwrap();
        let clock = FixedClock::at(Timestamp::from_millis(0));
        let mut db = Db::open(&dir.path().join("trama.db"), clock).unwrap();
        let checkout = db.open_workspace(&root).unwrap().checkout.id;
        fs::write(root.join("velho.bin"), [0xff, 0x00]).unwrap();
        fs::write(root.join("fica.bin"), [0xff, 0x01]).unwrap();
        let main = db.sync_checkout(checkout).unwrap().timeline;
        fs::remove_file(root.join("velho.bin")).unwrap();
        fs::write(root.join("a.txt"), "a\n").unwrap();
        db.sync_checkout(checkout).unwrap();
        assert!(count(&db, "tree_changes", main.tree_id) > 1);
        assert_eq!(count(&db, "blobs", main.tree_id), 2);

        db.compact_tree(main.tree_id).unwrap();

        assert_eq!(count(&db, "tree_changes", main.tree_id), 1);
        assert_eq!(count(&db, "blobs", main.tree_id), 1);
        let kept: Vec<u8> = db
            .conn
            .query_row(
                "SELECT hash FROM blobs WHERE tree_id = ?1",
                [main.tree_id.as_bytes()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(kept, ContentHash::of(&[0xff, 0x01]).as_bytes());
    }
}
