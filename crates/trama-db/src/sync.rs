//! O sync do checkout: traz o disco para a linha do tempo montada e guarda o índice da montagem.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction};
use trama_core::{Availability, CheckoutId, FileId, Timeline, Timestamp, TreeId};
use trama_sync::{CommitInfo, ContentHash, File, Heads, IndexEntry, Tree};

use crate::stored::{non_negative, parse, saturated};
use crate::workspaces::availability_of;
use crate::{Db, DbError, batch, marker, trees};

/// O resultado de um sync do checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Synced {
    /// A linha do tempo montada no checkout, depois do sync.
    pub timeline: Timeline,
    /// O que a pessoa precisa saber sobre o sync.
    pub warnings: Vec<SyncWarning>,
}

/// Um aviso do sync do checkout.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncWarning {
    /// O checkout não aceita escrita: o sync só importou do disco, e o que mudar na linha do
    /// tempo espera até o diretório aceitar escrita de novo.
    NotWritable {
        /// Por que a escrita falhou.
        reason: String,
    },
    /// O checkout de um repositório interno, que o sync da raiz sincroniza junto, não aceita
    /// escrita: o sync dele só importou do disco.
    RepositoryNotWritable {
        /// O checkout do repositório.
        checkout: CheckoutId,
        /// Por que a escrita falhou.
        reason: String,
    },
    /// O sync do checkout de um repositório interno, que o sync da raiz roda junto, não rodou e
    /// não gravou nada nele; o sync da raiz e o dos outros repositórios seguiram.
    RepositorySkipped {
        /// O checkout do repositório.
        checkout: CheckoutId,
        /// Por que o sync dele não rodou, como a pasta que sumiu.
        reason: String,
    },
}

pub(crate) fn checkout_root(conn: &Connection, checkout: CheckoutId) -> Result<String, DbError> {
    conn.query_row(
        "SELECT root_path FROM checkouts WHERE id = ?1",
        [checkout.as_bytes()],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "checkout",
        id: checkout.to_string(),
    })
}

/// A árvore da linha do tempo montada no checkout; no primeiro sync, uma árvore nova, com a
/// linha do tempo principal montada nele.
fn mounted_tree(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    actor: [u8; 16],
    now: Timestamp,
) -> Result<(Tree, Timeline), DbError> {
    if let Some(timeline) = trees::mounted(tx, checkout)? {
        return Ok((trees::load(tx, timeline.tree_id, actor)?, timeline));
    }
    let info = CommitInfo {
        message: "create tree",
        time: now,
    };
    let (tree, commit) = Tree::create(actor, info)?;
    let origin = trees::Origin {
        checkout,
        base_revision: None,
    };
    let timeline = trees::insert_tree(tx, origin, &commit.change, &commit.heads, now)?;
    trees::insert_mount(tx, checkout, timeline.id, &commit.heads, now)?;
    Ok((tree, timeline))
}

/// Os checkouts de repositório do workspace que ficam dentro do checkout, cada um com o caminho
/// relativo à raiz dele: no checkout da raiz, os dos repositórios internos.
fn inner_checkouts(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    root: &Path,
) -> Result<Vec<(CheckoutId, PathBuf)>, DbError> {
    let mut statement = tx.prepare(
        "SELECT id, root_path FROM checkouts
         WHERE workspace_id = (SELECT workspace_id FROM checkouts WHERE id = ?1)
           AND id <> ?1 AND repository_id IS NOT NULL
         ORDER BY root_path, created_at, id",
    )?;
    let rows = statement.query_map([checkout.as_bytes()], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut inner = Vec::new();
    for row in rows {
        let (id, path) = row?;
        if let Ok(relative) = Path::new(&path).strip_prefix(root)
            && !relative.as_os_str().is_empty()
        {
            inner.push((CheckoutId::from_bytes(&id)?, relative.to_path_buf()));
        }
    }
    Ok(inner)
}

pub(crate) fn read_index(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
) -> Result<Vec<IndexEntry>, DbError> {
    let mut statement = tx.prepare(
        "SELECT path, file_id, kind, executable, size, mtime_ns, hash FROM mount_files
         WHERE checkout_id = ?1",
    )?;
    let rows = statement.query_map([checkout.as_bytes()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, bool>(3)?,
            row.get::<_, i64>(4)?,
            row.get::<_, Option<i64>>(5)?,
            row.get::<_, Vec<u8>>(6)?,
        ))
    })?;
    rows.map(|row| {
        let (path, file, kind, executable, size, mtime, hash) = row?;
        Ok(IndexEntry {
            path,
            file: FileId::from_bytes(&file)?,
            kind: parse("mount_files.kind", &kind)?,
            executable,
            size: non_negative("mount_files.size", size)?,
            mtime,
            hash: ContentHash::from_bytes(&hash)?,
        })
    })
    .collect()
}

pub(crate) fn write_index(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    upserted: &[IndexEntry],
    removed: &[String],
) -> Result<(), DbError> {
    let owner = checkout.as_bytes();
    let removed: Vec<&dyn ToSql> = removed.iter().map(|path| path as &dyn ToSql).collect();
    batch::delete(tx, "mount_files", ("checkout_id", owner), "path", &removed)?;
    let values: Vec<_> = upserted
        .iter()
        .map(|entry| {
            (
                entry.file.as_bytes(),
                entry.kind.as_str(),
                saturated(entry.size),
                entry.hash.as_bytes(),
            )
        })
        .collect();
    let rows: Vec<[&dyn ToSql; 8]> = upserted
        .iter()
        .zip(&values)
        .map(|(entry, (file, kind, size, hash))| {
            [
                owner as &dyn ToSql,
                &entry.path,
                file,
                kind,
                &entry.executable,
                size,
                &entry.mtime,
                hash,
            ]
        })
        .collect();
    batch::insert(
        tx,
        "mount_files",
        [
            "checkout_id",
            "path",
            "file_id",
            "kind",
            "executable",
            "size",
            "mtime_ns",
            "hash",
        ],
        "ON CONFLICT (checkout_id, path) DO UPDATE SET file_id = excluded.file_id,
         kind = excluded.kind, executable = excluded.executable, size = excluded.size,
         mtime_ns = excluded.mtime_ns, hash = excluded.hash",
        &rows,
    )
}

/// Um diretório sumido não pode virar a exclusão de todos os arquivos da árvore: o checkout
/// indisponível é um erro.
pub(crate) fn ensure_available(conn: &Connection, checkout: CheckoutId) -> Result<(), DbError> {
    match availability_of(conn, checkout)? {
        Availability::Available => Ok(()),
        Availability::Unavailable => Err(DbError::CheckoutUnavailable {
            checkout: checkout.to_string(),
        }),
    }
}

/// Traz para a linha do tempo montada no checkout o que mudou no disco desde o último sync, e
/// guarda o índice. Devolve os checkouts de repositório que ficam dentro do checkout, cujas pastas
/// ficam de fora.
pub(crate) fn import(
    tx: &Transaction<'_>,
    tree: &mut Tree,
    checkout: CheckoutId,
    timeline: &Timeline,
    now: Timestamp,
) -> Result<Vec<(CheckoutId, PathBuf)>, DbError> {
    let root = checkout_root(tx, checkout)?;
    let root = Path::new(&root);
    let index = read_index(tx, checkout)?;
    // Cada repositório interno tem a própria árvore; a da raiz deixa as pastas deles de fora.
    let inner = inner_checkouts(tx, checkout, root)?;
    let mut excluded = marker::local_paths();
    excluded.extend(inner.iter().map(|(_, path)| path.clone()));
    let import = trama_sync::import(root, &excluded, &index)?;
    let info = CommitInfo {
        message: "import from disk",
        time: now,
    };
    // As edições do disco partem do que o disco reflete; a linha do tempo pode estar à frente.
    if let Some(commit) = tree.apply(&trees::disk_heads(tx, checkout)?, &import.edits, info)? {
        trees::insert_changes(tx, timeline.tree_id, std::slice::from_ref(&commit.change))?;
        let heads = tree.union(&trees::heads(tx, timeline.id)?, &commit.heads)?;
        trees::set_heads(tx, timeline.id, &heads)?;
        trees::set_disk_heads(tx, checkout, &commit.heads)?;
    }
    trees::insert_blobs(tx, timeline.tree_id, &import.blobs)?;
    write_index(tx, checkout, &import.upserted, &import.removed)?;
    Ok(inner)
}

/// Escreve no disco do checkout o que mudou nos `files` da linha do tempo montada nele, nos heads
/// `heads`, e guarda no índice o que ficou no disco.
pub(crate) fn export(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    tree: TreeId,
    heads: &Heads,
    files: &[File],
) -> Result<(), DbError> {
    let root = checkout_root(tx, checkout)?;
    let index = read_index(tx, checkout)?;
    let blobs = trees::blobs_of(tx, tree, trama_sync::outdated(files, &index))?;
    let exported = trama_sync::export(Path::new(&root), files, &index, &blobs)?;
    write_index(tx, checkout, &exported.upserted, &exported.removed)?;
    trees::set_disk_heads(tx, checkout, heads)
}

/// O aviso do sync do checkout de um repositório interno, dito no sync da raiz.
fn of_repository(checkout: CheckoutId, warning: SyncWarning) -> SyncWarning {
    match warning {
        SyncWarning::NotWritable { reason } => {
            SyncWarning::RepositoryNotWritable { checkout, reason }
        }
        warning => warning,
    }
}

impl Db {
    /// Sincroniza o checkout com a linha do tempo montada nele.
    ///
    /// O primeiro sync cria a árvore a partir do disco e a linha do tempo principal, montada no
    /// checkout. Os seguintes trazem para a linha do tempo montada o que mudou no disco desde o
    /// último sync. Nada fica gravado se o disco não pôde ser lido. Num checkout sem escrita, o
    /// sync só importa e devolve [`SyncWarning::NotWritable`].
    ///
    /// O sync do checkout da raiz de um workspace roda também o sync dos checkouts dos
    /// repositórios internos, cada um na própria transação, depois do sync da raiz. Um repositório
    /// indisponível, ou cujo disco não pôde ser lido, fica de fora com
    /// [`SyncWarning::RepositorySkipped`], sem parar os outros.
    pub fn sync_checkout(&mut self, checkout: CheckoutId) -> Result<Synced, DbError> {
        let (mut synced, inner) = self.sync_alone(checkout)?;
        for repository in inner {
            match self.sync_alone(repository) {
                Ok((repository_synced, _)) => {
                    let warnings = repository_synced.warnings.into_iter();
                    synced
                        .warnings
                        .extend(warnings.map(|warning| of_repository(repository, warning)));
                }
                Err(error @ (DbError::CheckoutUnavailable { .. } | DbError::Sync(_))) => {
                    synced.warnings.push(SyncWarning::RepositorySkipped {
                        checkout: repository,
                        reason: error.to_string(),
                    });
                }
                Err(error) => return Err(error),
            }
        }
        Ok(synced)
    }

    /// O sync de um checkout só, numa transação; devolve também os checkouts de repositório que
    /// ficam dentro dele.
    fn sync_alone(&mut self, checkout: CheckoutId) -> Result<(Synced, Vec<CheckoutId>), DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let root = checkout_root(tx, checkout)?;
            let root = Path::new(&root);
            ensure_available(tx, checkout)?;
            let (mut tree, timeline) = mounted_tree(tx, checkout, trees::actor(tx)?, now)?;
            let inner = import(tx, &mut tree, checkout, &timeline, now)?;
            let mut warnings = Vec::new();
            match trama_sync::check_writable(root) {
                Err(error) => warnings.push(SyncWarning::NotWritable {
                    reason: error.to_string(),
                }),
                Ok(()) => {
                    let heads = trees::heads(tx, timeline.id)?;
                    // O disco já reflete a linha do tempo, a não ser depois de um merge.
                    if trees::disk_heads(tx, checkout)? != heads {
                        let files = tree.files(&heads)?;
                        export(tx, checkout, timeline.tree_id, &heads, &files)?;
                    }
                }
            }
            let synced = Synced {
                timeline: trees::timeline(tx, timeline.id)?,
                warnings,
            };
            Ok((synced, inner.into_iter().map(|(id, _)| id).collect()))
        })
    }
}
