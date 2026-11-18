//! Pacotes de mudanças: uma instância exporta as mudanças de uma linha do tempo, e outra as
//! importa, sem rede.

use std::collections::{BTreeSet, HashSet};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, Timeline, TimelineId, Timestamp, TreeId};
use trama_sync::{Blob, ContentHash, Heads, Pack, PackError, Tree as Document};

use crate::{Db, DbError, marker, stored, sync, trees};

/// O epoch da árvore, se a instância a tem.
fn epoch_of(conn: &Connection, tree: TreeId) -> Result<Option<u64>, DbError> {
    conn.query_row(
        "SELECT epoch FROM trees WHERE id = ?1",
        [tree.as_bytes()],
        |row| row.get::<_, i64>(0),
    )
    .optional()?
    .map(|epoch| stored::non_negative("trees.epoch", epoch))
    .transpose()
}

/// A árvore passa a constar como compartilhada, e a compactação fica indisponível.
fn mark_shared(tx: &Transaction<'_>, tree: TreeId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE trees SET shared = 1 WHERE id = ?1",
        [tree.as_bytes()],
    )?;
    Ok(())
}

/// Grava a árvore que chega num pacote, com o id e o epoch dela, nascida no checkout de destino.
fn insert_tree(
    tx: &Transaction<'_>,
    pack: &Pack,
    checkout: CheckoutId,
    now: Timestamp,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO trees (id, checkout_id, epoch, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            pack.tree.as_bytes(),
            checkout.as_bytes(),
            stored::saturated(pack.epoch),
            now.as_millis()
        ],
    )?;
    Ok(())
}

/// A árvore da linha do tempo, se a instância a tem.
fn tree_of(conn: &Connection, timeline: TimelineId) -> Result<Option<TreeId>, DbError> {
    conn.query_row(
        "SELECT tree_id FROM timelines WHERE id = ?1",
        [timeline.as_bytes()],
        |row| row.get::<_, Vec<u8>>(0),
    )
    .optional()?
    .map(|tree| Ok(TreeId::from_bytes(&tree)?))
    .transpose()
}

/// A linha do tempo que espelha a de origem, com os heads dela: criada com o id da origem, ou,
/// quando `exists`, com os heads do pacote juntados aos dela.
fn mirror(
    tx: &Transaction<'_>,
    document: &Document,
    pack: &Pack,
    exists: bool,
    now: Timestamp,
) -> Result<Timeline, DbError> {
    if exists {
        let heads = document.union(&trees::heads(tx, pack.timeline)?, &pack.heads)?;
        trees::set_heads(tx, pack.timeline, &heads)?;
    } else {
        tx.execute(
            "INSERT INTO timelines (id, tree_id, heads, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![
                pack.timeline.as_bytes(),
                pack.tree.as_bytes(),
                pack.heads.to_bytes(),
                now.as_millis()
            ],
        )?;
    }
    trees::timeline(tx, pack.timeline)
}

impl Db {
    /// Os heads de todas as mudanças que a instância tem da árvore, de todas as linhas do tempo.
    ///
    /// É o que esta instância manda à outra para receber, em [`Db::export_changes`], só as
    /// mudanças que lhe faltam.
    pub fn tree_heads(&self, tree: TreeId) -> Result<Heads, DbError> {
        self.read(|tx| {
            trees::tree(tx, tree)?;
            Ok(trees::load(tx, tree, trees::actor(tx)?)?.heads())
        })
    }

    /// Exporta um pacote de mudanças da linha do tempo: o id da árvore, o epoch, a linha do tempo
    /// com os heads dela, as mudanças pedidas e os blobs que essas mudanças citam.
    ///
    /// As mudanças pedidas são as que levam ao estado da linha do tempo e que não estão no
    /// histórico de `have`, os heads que a outra instância informou por [`Db::tree_heads`]; sem
    /// `have`, todas. A árvore passa a constar como compartilhada, e a compactação dela fica
    /// indisponível.
    pub fn export_changes(
        &mut self,
        timeline: TimelineId,
        have: Option<&Heads>,
    ) -> Result<Vec<u8>, DbError> {
        self.write(|tx, _clock| {
            let found = trees::timeline(tx, timeline)?;
            let tree = trees::tree(tx, found.tree_id)?;
            let document = trees::load(tx, tree.id, trees::actor(tx)?)?;
            let heads = trees::heads(tx, timeline)?;
            let changes = document.changes(&heads, have)?;
            let mut cited = BTreeSet::new();
            for change in &changes {
                cited.extend(change.blobs()?);
            }
            let cited: Vec<ContentHash> = cited.into_iter().collect();
            let mut found_blobs = trees::blobs(tx, tree.id, &cited)?;
            let blobs = cited
                .into_iter()
                .map(|hash| {
                    let bytes = found_blobs.remove(&hash).ok_or_else(|| DbError::NotFound {
                        entity: "blob",
                        id: hash.to_string(),
                    })?;
                    Ok(Blob { hash, bytes })
                })
                .collect::<Result<_, DbError>>()?;
            mark_shared(tx, tree.id)?;
            let pack = Pack {
                tree: tree.id,
                epoch: tree.epoch,
                timeline,
                heads,
                changes,
                blobs,
            };
            Ok(pack.to_bytes()?)
        })
    }

    /// Importa um pacote de mudanças e devolve a linha do tempo que espelha a de origem.
    ///
    /// Quando a instância não tem a árvore, ela nasce aqui com o id e o epoch do pacote, e
    /// `checkout` vira o checkout de origem dela ([`trama_core::Tree::checkout_id`]), como se ela
    /// tivesse nascido nele: [`Db::checkout_trees`] a lista entre as árvores desse checkout, as
    /// linhas do tempo dela são montadas no workspace dele, e a árvore acompanha o checkout quando
    /// o workspace dele é adotado. Quando a árvore já existe, `checkout` não muda nada.
    ///
    /// A linha do tempo que espelha a de origem tem o id dela e os heads do pacote; se já existe,
    /// recebe os heads do pacote juntados aos dela, e o próximo sync de um checkout que a monta
    /// escreve o resultado no disco. A árvore passa a constar como compartilhada, e a compactação
    /// dela fica indisponível.
    pub fn import_changes(
        &mut self,
        checkout: CheckoutId,
        pack: &[u8],
    ) -> Result<Timeline, DbError> {
        let pack = Pack::from_bytes(pack)?;
        self.write(|tx, clock| {
            let now = clock.now();
            let (mut document, exists) = document_for_pack(tx, &pack, checkout)?;
            let stored: HashSet<ContentHash> =
                trees::blob_hashes(tx, pack.tree)?.into_iter().collect();
            document.receive(&pack, &marker::local_paths(), &stored)?;
            let mirrored = tree_of(tx, pack.timeline)?;
            if mirrored.is_some_and(|tree| tree != pack.tree) {
                return Err(PackError::TimelineOfOtherTree {
                    timeline: pack.timeline,
                }
                .into());
            }
            if !exists {
                insert_tree(tx, &pack, checkout, now)?;
            }
            trees::insert_changes(tx, pack.tree, &pack.changes)?;
            trees::insert_blobs(tx, pack.tree, &pack.blobs)?;
            let timeline = mirror(tx, &document, &pack, mirrored.is_some(), now)?;
            mark_shared(tx, pack.tree)?;
            Ok(timeline)
        })
    }
}

fn document_for_pack(
    tx: &Transaction<'_>,
    pack: &Pack,
    checkout: CheckoutId,
) -> Result<(Document, bool), DbError> {
    let actor = trees::actor(tx)?;
    let existing = epoch_of(tx, pack.tree)?;
    // Antes de aplicar qualquer coisa: as mudanças de outro epoch dependem de um histórico
    // que esta instância não tem.
    let document = match existing {
        Some(local) if local != pack.epoch => {
            return Err(DbError::OtherEpoch {
                tree: pack.tree,
                pack: pack.epoch,
                local,
            });
        }
        Some(_) => trees::load(tx, pack.tree, actor)?,
        None => {
            sync::checkout_root(tx, checkout)?;
            Document::load::<Vec<u8>>(&[], actor)?
        }
    };
    Ok((document, existing.is_some()))
}
