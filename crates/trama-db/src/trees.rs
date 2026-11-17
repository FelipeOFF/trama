//! Árvores, linhas do tempo e blobs: o que o `trama-sync` edita em memória, guardado no banco.

use std::collections::HashMap;
use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params};
use trama_core::{CheckoutId, DatabaseId, FileId, Timeline, TimelineId, Timestamp, TreeId};
use trama_sync::{Change, Content, ContentHash, File, Heads, Tree};

use crate::{Db, DbError, batch, stored};

/// Um arquivo de uma linha do tempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineFile {
    /// O id do arquivo, que fica o mesmo quando ele é renomeado.
    pub id: FileId,
    /// O caminho relativo à raiz do checkout.
    pub path: PathBuf,
    pub executable: bool,
    pub content: FileContent,
}

/// O conteúdo de um arquivo de uma linha do tempo; o tipo do arquivo sai da variante.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileContent {
    /// Texto UTF-8 de até 1 MiB.
    Text(String),
    /// Qualquer outro conteúdo, inteiro.
    Binary(Vec<u8>),
    /// Um symlink, pelo alvo.
    Link(PathBuf),
}

const TREE_COLUMNS: &str = "id, checkout_id, base_revision, epoch, shared, created_at";

struct RawTree {
    id: Vec<u8>,
    checkout_id: Vec<u8>,
    base_revision: Option<String>,
    epoch: i64,
    shared: bool,
    created_at: i64,
}

impl RawTree {
    fn into_tree(self) -> Result<trama_core::Tree, DbError> {
        Ok(trama_core::Tree {
            id: TreeId::from_bytes(&self.id)?,
            checkout_id: CheckoutId::from_bytes(&self.checkout_id)?,
            base_revision: self.base_revision,
            epoch: stored::non_negative("trees.epoch", self.epoch)?,
            shared: self.shared,
            created_at: Timestamp::from_millis(self.created_at),
        })
    }
}

fn read_tree(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawTree> {
    Ok(RawTree {
        id: row.get(0)?,
        checkout_id: row.get(1)?,
        base_revision: row.get(2)?,
        epoch: row.get(3)?,
        shared: row.get(4)?,
        created_at: row.get(5)?,
    })
}

const TIMELINE_COLUMNS: &str = "id, tree_id, origin_id, archived, created_at";

struct RawTimeline {
    id: Vec<u8>,
    tree_id: Vec<u8>,
    origin_id: Option<Vec<u8>>,
    archived: bool,
    created_at: i64,
}

impl RawTimeline {
    fn into_timeline(self) -> Result<Timeline, DbError> {
        Ok(Timeline {
            id: TimelineId::from_bytes(&self.id)?,
            tree_id: TreeId::from_bytes(&self.tree_id)?,
            origin_id: self
                .origin_id
                .map(|bytes| TimelineId::from_bytes(&bytes))
                .transpose()?,
            archived: self.archived,
            created_at: Timestamp::from_millis(self.created_at),
        })
    }
}

fn read_timeline(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawTimeline> {
    Ok(RawTimeline {
        id: row.get(0)?,
        tree_id: row.get(1)?,
        origin_id: row.get(2)?,
        archived: row.get(3)?,
        created_at: row.get(4)?,
    })
}

/// A linha do tempo pelo id.
pub(crate) fn timeline(conn: &Connection, id: TimelineId) -> Result<Timeline, DbError> {
    conn.query_row(
        &format!("SELECT {TIMELINE_COLUMNS} FROM timelines WHERE id = ?1"),
        [id.as_bytes()],
        read_timeline,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "linha do tempo",
        id: id.to_string(),
    })?
    .into_timeline()
}

/// A árvore pelo id.
pub(crate) fn tree(conn: &Connection, id: TreeId) -> Result<trama_core::Tree, DbError> {
    conn.query_row(
        &format!("SELECT {TREE_COLUMNS} FROM trees WHERE id = ?1"),
        [id.as_bytes()],
        read_tree,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "árvore",
        id: id.to_string(),
    })?
    .into_tree()
}

/// As linhas do tempo da árvore, arquivadas inclusive, da mais antiga para a mais nova.
pub(crate) fn timelines_of(conn: &Connection, tree: TreeId) -> Result<Vec<Timeline>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {TIMELINE_COLUMNS} FROM timelines WHERE tree_id = ?1 ORDER BY created_at, rowid"
    ))?;
    let rows = statement.query_map([tree.as_bytes()], read_timeline)?;
    rows.map(|row| row?.into_timeline()).collect()
}

/// As linhas do tempo da árvore, arquivadas inclusive, da mais antiga para a mais nova, cada uma
/// com os heads gravados.
pub(crate) fn timelines_with_heads(
    conn: &Connection,
    tree: TreeId,
) -> Result<Vec<(Timeline, Heads)>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {TIMELINE_COLUMNS}, heads FROM timelines WHERE tree_id = ?1
         ORDER BY created_at, rowid"
    ))?;
    let rows = statement.query_map([tree.as_bytes()], |row| {
        Ok((read_timeline(row)?, row.get::<_, Vec<u8>>(5)?))
    })?;
    rows.map(|row| {
        let (timeline, heads) = row?;
        Ok((timeline.into_timeline()?, Heads::from_bytes(&heads)?))
    })
    .collect()
}

/// Um checkout que monta uma linha do tempo, com a raiz registrada.
pub(crate) struct Mounting {
    pub(crate) checkout: CheckoutId,
    pub(crate) timeline: TimelineId,
    pub(crate) root: PathBuf,
}

/// Os checkouts que montam alguma das linhas do tempo, do mais antigo para o mais novo, numa
/// leitura só.
pub(crate) fn mounting(
    conn: &Connection,
    timelines: &[TimelineId],
) -> Result<Vec<Mounting>, DbError> {
    let ids: Vec<&dyn ToSql> = timelines
        .iter()
        .map(|id| id.as_bytes() as &dyn ToSql)
        .collect();
    let rows = batch::select(
        conn,
        "SELECT mounts.checkout_id, mounts.timeline_id, checkouts.root_path FROM mounts
         JOIN checkouts ON checkouts.id = mounts.checkout_id
         WHERE mounts.timeline_id IN ({list})
         ORDER BY mounts.created_at, mounts.rowid",
        &[],
        &ids,
        |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    rows.into_iter()
        .map(|(checkout, timeline, root)| {
            Ok(Mounting {
                checkout: CheckoutId::from_bytes(&checkout)?,
                timeline: TimelineId::from_bytes(&timeline)?,
                root: PathBuf::from(root),
            })
        })
        .collect()
}

/// A linha do tempo montada no checkout, se ele já monta uma.
pub(crate) fn mounted(
    conn: &Connection,
    checkout: CheckoutId,
) -> Result<Option<Timeline>, DbError> {
    conn.query_row(
        &format!(
            "SELECT {TIMELINE_COLUMNS} FROM timelines
             WHERE id = (SELECT timeline_id FROM mounts WHERE checkout_id = ?1)"
        ),
        [checkout.as_bytes()],
        read_timeline,
    )
    .optional()?
    .map(RawTimeline::into_timeline)
    .transpose()
}

/// Monta a linha do tempo no checkout, cujo disco reflete os heads `disk`.
pub(crate) fn insert_mount(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    timeline: TimelineId,
    disk: &Heads,
    now: Timestamp,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO mounts (checkout_id, timeline_id, disk_heads, created_at)
         VALUES (?1, ?2, ?3, ?4)",
        params![
            checkout.as_bytes(),
            timeline.as_bytes(),
            disk.to_bytes(),
            now.as_millis()
        ],
    )?;
    Ok(())
}

/// Os heads que o disco do checkout reflete: a importação parte deles.
pub(crate) fn disk_heads(conn: &Connection, checkout: CheckoutId) -> Result<Heads, DbError> {
    let bytes: Vec<u8> = conn.query_row(
        "SELECT disk_heads FROM mounts WHERE checkout_id = ?1",
        [checkout.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(Heads::from_bytes(&bytes)?)
}

pub(crate) fn set_disk_heads(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    heads: &Heads,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE mounts SET disk_heads = ?2 WHERE checkout_id = ?1",
        params![checkout.as_bytes(), heads.to_bytes()],
    )?;
    Ok(())
}

/// Se a última escrita deixou de fora do disco do checkout um arquivo da linha do tempo que o
/// índice não tem, como um arquivo novo num caminho ocupado.
pub(crate) fn unwritten(conn: &Connection, checkout: CheckoutId) -> Result<bool, DbError> {
    Ok(conn.query_row(
        "SELECT unwritten FROM mounts WHERE checkout_id = ?1",
        [checkout.as_bytes()],
        |row| row.get(0),
    )?)
}

/// O disco do checkout passa a refletir `heads`, menos os arquivos que a escrita deixou de fora
/// quando `unwritten`.
pub(crate) fn set_written(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    heads: &Heads,
    unwritten: bool,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE mounts SET disk_heads = ?2, unwritten = ?3 WHERE checkout_id = ?1",
        params![checkout.as_bytes(), heads.to_bytes(), unwritten],
    )?;
    Ok(())
}

/// Os heads gravados da linha do tempo.
pub(crate) fn heads(conn: &Connection, timeline: TimelineId) -> Result<Heads, DbError> {
    let bytes: Vec<u8> = conn.query_row(
        "SELECT heads FROM timelines WHERE id = ?1",
        [timeline.as_bytes()],
        |row| row.get(0),
    )?;
    Ok(Heads::from_bytes(&bytes)?)
}

pub(crate) fn set_heads(
    tx: &Transaction<'_>,
    timeline: TimelineId,
    heads: &Heads,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE timelines SET heads = ?2 WHERE id = ?1",
        params![timeline.as_bytes(), heads.to_bytes()],
    )?;
    Ok(())
}

/// O actor desta instância nas árvores: o id do banco.
pub(crate) fn actor(conn: &Connection) -> Result<[u8; 16], DbError> {
    let id: Vec<u8> = conn.query_row("SELECT id FROM database WHERE singleton = 1", [], |row| {
        row.get(0)
    })?;
    Ok(*DatabaseId::from_bytes(&id)?.as_bytes())
}

/// A árvore com todas as mudanças gravadas.
pub(crate) fn load(conn: &Connection, tree: TreeId, actor: [u8; 16]) -> Result<Tree, DbError> {
    let mut statement = conn.prepare("SELECT bytes FROM tree_changes WHERE tree_id = ?1")?;
    let changes = statement
        .query_map([tree.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Tree::load(&changes, actor)?)
}

/// A árvore que nasce no checkout: do disco dele, ou de `base_revision`, um commit do git dele.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Origin<'a> {
    pub(crate) checkout: CheckoutId,
    pub(crate) base_revision: Option<&'a str>,
}

/// Grava uma árvore nova com a primeira mudança e a linha do tempo principal, nela.
pub(crate) fn insert_tree(
    tx: &Transaction<'_>,
    origin: Origin<'_>,
    change: &Change,
    heads: &Heads,
    now: Timestamp,
) -> Result<Timeline, DbError> {
    let tree = TreeId::new();
    tx.execute(
        "INSERT INTO trees (id, checkout_id, base_revision, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            tree.as_bytes(),
            origin.checkout.as_bytes(),
            origin.base_revision,
            now.as_millis()
        ],
    )?;
    insert_changes(tx, tree, std::slice::from_ref(change))?;
    let timeline = TimelineId::new();
    tx.execute(
        "INSERT INTO timelines (id, tree_id, heads, created_at) VALUES (?1, ?2, ?3, ?4)",
        params![
            timeline.as_bytes(),
            tree.as_bytes(),
            heads.to_bytes(),
            now.as_millis()
        ],
    )?;
    self::timeline(tx, timeline)
}

pub(crate) fn insert_changes(
    tx: &Transaction<'_>,
    tree: TreeId,
    changes: &[Change],
) -> Result<(), DbError> {
    let tree = tree.as_bytes();
    let bytes: Vec<&[u8]> = changes.iter().map(Change::bytes).collect();
    let rows: Vec<[&dyn ToSql; 3]> = changes
        .iter()
        .zip(&bytes)
        .map(|(change, bytes)| [tree as &dyn ToSql, change.hash(), bytes])
        .collect();
    batch::insert(
        tx,
        "tree_changes",
        ["tree_id", "hash", "bytes"],
        "ON CONFLICT DO NOTHING",
        &rows,
    )
}

pub(crate) fn insert_blobs(
    tx: &Transaction<'_>,
    tree: TreeId,
    blobs: &[(ContentHash, Vec<u8>)],
) -> Result<(), DbError> {
    let tree = tree.as_bytes();
    let rows: Vec<[&dyn ToSql; 3]> = blobs
        .iter()
        .map(|(hash, bytes)| [tree as &dyn ToSql, hash.as_bytes(), bytes])
        .collect();
    batch::insert(
        tx,
        "blobs",
        ["tree_id", "hash", "bytes"],
        "ON CONFLICT DO NOTHING",
        &rows,
    )
}

/// Os hashes de todos os blobs guardados da árvore.
pub(crate) fn blob_hashes(conn: &Connection, tree: TreeId) -> Result<Vec<ContentHash>, DbError> {
    let mut statement = conn.prepare("SELECT hash FROM blobs WHERE tree_id = ?1")?;
    let rows = statement.query_map([tree.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
    rows.map(|hash| Ok(ContentHash::from_bytes(&hash?)?))
        .collect()
}

/// Os blobs dos binários entre os arquivos, pelo hash.
pub(crate) fn blobs_of<'a>(
    conn: &Connection,
    tree: TreeId,
    files: impl IntoIterator<Item = &'a File>,
) -> Result<HashMap<ContentHash, Vec<u8>>, DbError> {
    let hashes: Vec<ContentHash> = files
        .into_iter()
        .filter_map(|file| match file.content {
            Content::Binary(hash) => Some(hash),
            _ => None,
        })
        .collect();
    blobs(conn, tree, &hashes)
}

/// Os blobs pedidos, pelo hash; um só statement por bloco de hashes.
pub(crate) fn blobs(
    conn: &Connection,
    tree: TreeId,
    hashes: &[ContentHash],
) -> Result<HashMap<ContentHash, Vec<u8>>, DbError> {
    let values: Vec<&dyn ToSql> = hashes
        .iter()
        .map(|hash| hash.as_bytes() as &dyn ToSql)
        .collect();
    batch::select(
        conn,
        "SELECT hash, bytes FROM blobs WHERE tree_id = ? AND hash IN ({list})",
        &[tree.as_bytes()],
        &values,
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )?
    .into_iter()
    .map(|(hash, bytes)| Ok((ContentHash::from_bytes(&hash)?, bytes)))
    .collect()
}

impl Db {
    /// A árvore pelo id, com o checkout de onde ela nasceu, a revisão base e o epoch.
    pub fn tree(&self, id: TreeId) -> Result<trama_core::Tree, DbError> {
        tree(&self.conn, id)
    }

    /// As árvores que nasceram no checkout, da mais antiga para a mais nova: a do disco e as das
    /// revisões git dele.
    pub fn checkout_trees(&self, checkout: CheckoutId) -> Result<Vec<trama_core::Tree>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {TREE_COLUMNS} FROM trees WHERE checkout_id = ?1 ORDER BY created_at, rowid"
        ))?;
        let rows = statement.query_map([checkout.as_bytes()], read_tree)?;
        rows.map(|row| row?.into_tree()).collect()
    }

    /// Cria uma linha do tempo a partir de `origin`, com o estado dela, e registra `origin` como
    /// a origem da nova.
    ///
    /// O fork copia os heads: as duas linhas do tempo seguem separadas a partir daí. Ele não lê o
    /// disco, então uma edição de um checkout que monta `origin` e ainda não passou por um sync
    /// fica de fora.
    pub fn fork_timeline(&mut self, origin: TimelineId) -> Result<Timeline, DbError> {
        self.write(|tx, clock| {
            let source = timeline(tx, origin)?;
            let fork = TimelineId::new();
            tx.execute(
                "INSERT INTO timelines (id, tree_id, heads, origin_id, created_at)
                 SELECT ?1, tree_id, heads, id, ?2 FROM timelines WHERE id = ?3",
                params![
                    fork.as_bytes(),
                    clock.now().as_millis(),
                    source.id.as_bytes()
                ],
            )?;
            timeline(tx, fork)
        })
    }

    /// As linhas do tempo da árvore, da mais antiga para a mais nova; as arquivadas vêm com
    /// [`Timeline::archived`] ligado.
    pub fn timelines(&self, tree: TreeId) -> Result<Vec<Timeline>, DbError> {
        self.read(|tx| {
            self::tree(tx, tree)?;
            timelines_of(tx, tree)
        })
    }

    /// A linha do tempo montada no checkout, se ele já monta uma.
    pub fn mounted_timeline(&self, checkout: CheckoutId) -> Result<Option<Timeline>, DbError> {
        mounted(&self.conn, checkout)
    }

    /// Os arquivos de uma linha do tempo, por caminho, com tipo, bit de execução e conteúdo.
    pub fn timeline_files(&self, id: TimelineId) -> Result<Vec<TimelineFile>, DbError> {
        self.read(|tx| {
            let timeline = timeline(tx, id)?;
            let tree = load(tx, timeline.tree_id, actor(tx)?)?;
            let files = tree.files(&heads(tx, id)?)?;
            let blobs = blobs_of(tx, timeline.tree_id, &files)?;
            files
                .into_iter()
                .map(|file| {
                    let content = match file.content {
                        Content::Text(text) => FileContent::Text(text),
                        Content::Link(target) => FileContent::Link(PathBuf::from(target)),
                        Content::Binary(hash) => {
                            FileContent::Binary(blobs.get(&hash).cloned().ok_or_else(|| {
                                DbError::NotFound {
                                    entity: "blob",
                                    id: hash.to_string(),
                                }
                            })?)
                        }
                    };
                    Ok(TimelineFile {
                        id: file.id,
                        path: PathBuf::from(file.path),
                        executable: file.executable,
                        content,
                    })
                })
                .collect()
        })
    }
}
