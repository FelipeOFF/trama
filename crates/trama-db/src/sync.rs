//! O sync do checkout: traz o disco para a linha do tempo montada, escreve no disco o que mudou
//! nela e guarda o índice da montagem.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction};
use trama_core::{
    Availability, CheckoutId, FileId, Redactions, Timeline, Timestamp, TreeId, TurnId,
};
use trama_sync::{
    CommitInfo, Content, ContentHash, Edit, File, Heads, Import, IndexEntry, PostponeReason,
    Postponed, SyncError, Tree as Document,
};

use crate::stored::{non_negative, parse, saturated};
use crate::turn_versions::TurnMoment;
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
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncWarning {
    /// O checkout não aceita escrita: o sync só importou do disco, e o que mudar na linha do
    /// tempo espera até o diretório aceitar escrita de novo.
    NotWritable {
        /// Por que a escrita falhou.
        reason: String,
    },
    /// O checkout de um repositório interno, ou outro checkout dentro da raiz, que o sync da raiz
    /// sincroniza junto, não aceita escrita: o sync dele só importou do disco.
    RepositoryNotWritable {
        /// O checkout do repositório.
        checkout: CheckoutId,
        /// Por que a escrita falhou.
        reason: String,
    },
    /// A escrita deixou um caminho do checkout como estava, para o próximo sync, pelo motivo em
    /// `reason`.
    Postponed {
        /// O checkout do arquivo.
        checkout: CheckoutId,
        /// O caminho relativo à raiz do checkout.
        path: PathBuf,
        #[serde(with = "postpone_reason")]
        reason: PostponeReason,
    },
    /// O sync do checkout de um repositório interno, ou de outro checkout dentro da raiz, que o sync
    /// da raiz roda junto, não rodou e não gravou nada nele; o sync da raiz e o dos outros seguiram.
    RepositorySkipped {
        /// O checkout do repositório.
        checkout: CheckoutId,
        /// Por que o sync dele não rodou, como a pasta que sumiu.
        reason: String,
    },
}

/// A raiz registrada do checkout.
pub fn checkout_root(conn: &Connection, checkout: CheckoutId) -> Result<PathBuf, DbError> {
    let root: Option<String> = conn
        .query_row(
            "SELECT root_path FROM checkouts WHERE id = ?1",
            [checkout.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    root.map(PathBuf::from).ok_or_else(|| DbError::NotFound {
        entity: "checkout",
        id: checkout.to_string(),
    })
}

/// Cria e monta a linha do tempo principal no primeiro sync do checkout.
fn create_mount(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    actor: [u8; 16],
    now: Timestamp,
) -> Result<(Document, Timeline), DbError> {
    let info = CommitInfo {
        message: "create tree",
        time: now,
    };
    let (tree, commit) = Document::create(actor, info)?;
    let origin = trees::Origin {
        checkout,
        base_revision: None,
    };
    let timeline = trees::insert_tree(tx, origin, &commit.change, &commit.heads, now)?;
    trees::insert_mount(tx, checkout, timeline.id, &commit.heads, now)?;
    Ok((tree, timeline))
}

/// Um outro checkout que fica dentro do checkout, com o caminho relativo à raiz dele.
struct Inner {
    id: CheckoutId,
    path: PathBuf,
    /// Se é do mesmo workspace: no checkout da raiz, um repositório interno ou um checkout que veio
    /// com um workspace adotado, como um repositório interno de um repositório interno (E40); num
    /// checkout de repositório, um desses últimos que fica dentro dele.
    same_workspace: bool,
}

/// Os outros checkouts, de qualquer workspace, que ficam dentro do checkout, como um repositório
/// que a E39 deixou no workspace de dentro.
fn inner_checkouts(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    root: &Path,
) -> Result<Vec<Inner>, DbError> {
    let mut statement = tx.prepare(
        "SELECT id, root_path,
                workspace_id = (SELECT workspace_id FROM checkouts WHERE id = ?1)
         FROM checkouts
         WHERE id <> ?1
         ORDER BY root_path, created_at, id",
    )?;
    let rows = statement.query_map([checkout.as_bytes()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, bool>(2)?,
        ))
    })?;
    let mut inner = Vec::new();
    for row in rows {
        let (id, path, same_workspace) = row?;
        if let Ok(relative) = Path::new(&path).strip_prefix(root)
            && !relative.as_os_str().is_empty()
        {
            inner.push(Inner {
                id: CheckoutId::from_bytes(&id)?,
                path: relative.to_path_buf(),
                same_workspace,
            });
        }
    }
    Ok(inner)
}

/// Os membros do workspace virtual, quando o checkout é a raiz dele; nenhum nos outros.
fn root_members(tx: &Transaction<'_>, checkout: CheckoutId) -> Result<Vec<crate::Member>, DbError> {
    let (workspace, root): (Vec<u8>, bool) = tx.query_row(
        "SELECT workspace_id, workspace_root FROM checkouts WHERE id = ?1",
        [checkout.as_bytes()],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if !root {
        return Ok(Vec::new());
    }
    let workspace = trama_core::WorkspaceId::from_bytes(&workspace)?;
    Ok(crate::members::virtual_members(tx, workspace)?.unwrap_or_default())
}

/// O que o sync do checkout deixa de fora, na importação e na escrita.
struct Excluded {
    /// Os caminhos relativos à raiz do checkout: o marcador e as pastas dos checkouts que ficam
    /// dentro dele, de qualquer workspace (E47), para duas árvores nunca cobrirem os mesmos
    /// arquivos.
    paths: Vec<PathBuf>,
    /// Os checkouts do mesmo workspace que ficam dentro do checkout, cada um com a própria árvore,
    /// que o sync dele roda junto.
    inner: Vec<CheckoutId>,
}

fn excluded(tx: &Transaction<'_>, checkout: CheckoutId, root: &Path) -> Result<Excluded, DbError> {
    let inner = inner_checkouts(tx, checkout, root)?;
    let mut paths = marker::local_paths();
    paths.extend(inner.iter().map(|inner| inner.path.clone()));
    let mut ids: Vec<CheckoutId> = inner
        .into_iter()
        .filter(|inner| inner.same_workspace)
        .map(|inner| inner.id)
        .collect();
    // Na raiz de um workspace virtual, os membros ficam fora dela, e os links com o apelido não
    // entram na árvore: o sync da raiz roda o de cada membro (K38).
    for member in root_members(tx, checkout)? {
        paths.push(PathBuf::from(&member.alias));
        if !ids.contains(&member.checkout) {
            ids.push(member.checkout);
        }
    }
    Ok(Excluded { paths, inner: ids })
}

/// The paths, relative to the checkout's root, its sync leaves out.
pub fn excluded_paths(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    root: &Path,
) -> Result<Vec<PathBuf>, DbError> {
    Ok(excluded(tx, checkout, root)?.paths)
}

pub fn read_index(tx: &Transaction<'_>, checkout: CheckoutId) -> Result<Vec<IndexEntry>, DbError> {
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

pub fn write_index(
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
pub fn ensure_available(conn: &Connection, checkout: CheckoutId) -> Result<(), DbError> {
    match availability_of(conn, checkout)? {
        Availability::Available => Ok(()),
        Availability::Unavailable => Err(DbError::CheckoutUnavailable {
            checkout: checkout.to_string(),
        }),
    }
}

/// Traz para a linha do tempo montada no checkout o que mudou no disco desde o último sync, e
/// guarda o índice. As pastas dos outros checkouts que ficam dentro do checkout, de qualquer
/// workspace, ficam de fora; devolve os do mesmo workspace, que o sync dele roda junto.
pub fn import(
    tx: &Transaction<'_>,
    tree: &mut Document,
    checkout: CheckoutId,
    timeline: &Timeline,
    now: Timestamp,
) -> Result<Vec<CheckoutId>, DbError> {
    let pending = read_import(tx, checkout, None)?;
    persist_import(
        tx,
        tree,
        checkout,
        timeline,
        now,
        pending.index,
        pending.import,
    )?;
    Ok(pending.inner)
}

struct DiskImport {
    index: Vec<IndexEntry>,
    import: Import,
    inner: Vec<CheckoutId>,
}

fn read_import(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    redactions: Option<&Redactions>,
) -> Result<DiskImport, DbError> {
    let root = checkout_root(tx, checkout)?;
    let index = read_index(tx, checkout)?;
    let excluded = excluded(tx, checkout, &root)?;
    let import = trama_sync::import(&root, &excluded.paths, &index)?;
    if let Some(redactions) = redactions {
        reject_protected_content(&import, redactions)?;
    }
    Ok(DiskImport {
        index,
        import,
        inner: excluded.inner,
    })
}

fn persist_import(
    tx: &Transaction<'_>,
    tree: &mut Document,
    checkout: CheckoutId,
    timeline: &Timeline,
    now: Timestamp,
    index: Vec<IndexEntry>,
    import: Import,
) -> Result<(), DbError> {
    let info = CommitInfo {
        message: "import from disk",
        time: now,
    };
    // As edições do disco partem do que o disco reflete, e não da linha do tempo, que pode estar à
    // frente dele depois de um merge; um arquivo que a escrita pulou parte dos heads dele.
    let disk = trees::disk_heads(tx, checkout)?;
    let behind = read_behind(tx, checkout)?;
    let mut base: HashMap<FileId, Heads> = index
        .iter()
        .filter_map(|entry| Some((entry.file, behind.get(&entry.path)?.clone())))
        .collect();
    let mut heads = trees::heads(tx, timeline.id)?;
    let (disk_after, changes) =
        apply_import(tree, import.edits, &disk, &mut base, &mut heads, info)?;
    if !changes.is_empty() {
        trees::insert_changes(tx, timeline.tree_id, &changes)?;
        trees::set_heads(tx, timeline.id, &heads)?;
        trees::set_disk_heads(tx, checkout, &disk_after)?;
    }
    trees::insert_blobs(tx, timeline.tree_id, &import.blobs)?;
    let changed = (import.upserted, import.removed.as_slice());
    rewrite_index(tx, checkout, index, changed, &behind, |entry| {
        base.get(&entry.file)
            .filter(|heads| **heads != disk_after)
            .cloned()
    })?;
    Ok(())
}

/// The tree is also materialized back to disk. Reject the import before storing bytes that
/// the redactor would replace.
fn reject_protected_content(import: &Import, redactions: &Redactions) -> Result<(), SyncError> {
    let protected = |text: &str| matches!(redactions.text(text), Cow::Owned(_));
    let contents = import.edits.iter().filter_map(|edit| match edit {
        Edit::Create { content, .. } | Edit::Write { content, .. } => match content {
            Content::Text(text) | Content::Link(text) => Some(text),
            Content::Binary(_) => None,
        },
        _ => None,
    });
    if import.upserted.iter().any(|entry| protected(&entry.path))
        || contents.into_iter().any(|text| protected(text))
        || import
            .blobs
            .iter()
            .any(|blob| protected(&String::from_utf8_lossy(&blob.bytes)))
    {
        return Err(SyncError::ProtectedContent);
    }
    Ok(())
}

/// Escreve no disco do checkout o que mudou nos `files` da linha do tempo montada nele, nos heads
/// `heads`, e guarda no índice o que ficou no disco. Devolve o que ficou para o próximo sync.
fn export(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    tree: TreeId,
    heads: &Heads,
    files: &[File],
) -> Result<Vec<Postponed>, DbError> {
    let root = checkout_root(tx, checkout)?;
    let index = read_index(tx, checkout)?;
    let blobs = trees::blobs_of(tx, tree, trama_sync::outdated(files, &index))?;
    let excluded = excluded(tx, checkout, &root)?;
    let exported = trama_sync::export(&root, &excluded.paths, files, &index, &blobs)?;
    // O disco passa a refletir `heads`, menos nos arquivos que a escrita deixou como estavam, que
    // guardam os heads de antes.
    let disk = trees::disk_heads(tx, checkout)?;
    let behind = read_behind(tx, checkout)?;
    let wanted: HashMap<&str, &File> = files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    let changed = (exported.upserted, exported.removed.as_slice());
    let after = rewrite_index(tx, checkout, index, changed, &behind, |entry| {
        let reflected = wanted
            .get(entry.path.as_str())
            .is_some_and(|file| entry.reflects(file));
        (!reflected).then(|| behind.get(&entry.path).unwrap_or(&disk).clone())
    })?;
    // Um arquivo sem entrada no índice, como um novo num caminho ocupado, não fica em
    // `mount_files_behind`; a montagem lembra que o disco não o tem, e o próximo sync escreve.
    let indexed: HashSet<&str> = after.iter().map(|entry| entry.path.as_str()).collect();
    let unwritten = wanted.keys().any(|path| !indexed.contains(path));
    trees::set_written(tx, checkout, heads, unwritten)?;
    Ok(exported.postponed)
}

/// Grava no índice o que a importação ou a escrita mudou e guarda os heads que o disco reflete
/// em cada arquivo do índice novo que ficou atrás dos da montagem, pelos heads que `behind_of`
/// devolve; `behind` são os de antes. Devolve o índice novo.
fn rewrite_index(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    index: Vec<IndexEntry>,
    (upserted, removed): (Vec<IndexEntry>, &[String]),
    behind: &HashMap<String, Heads>,
    behind_of: impl Fn(&IndexEntry) -> Option<Heads>,
) -> Result<Vec<IndexEntry>, DbError> {
    write_index(tx, checkout, &upserted, removed)?;
    let after = updated(index, upserted, removed);
    let behind_after: HashMap<String, Heads> = after
        .iter()
        .filter_map(|entry| Some((entry.path.clone(), behind_of(entry)?)))
        .collect();
    if behind_after != *behind {
        write_behind(tx, checkout, &behind_after)?;
    }
    Ok(after)
}

/// Um aviso da escrita no disco de um checkout, no sync ou no merge.
pub trait DiskWarning: Sized {
    /// O checkout não aceita escrita, pelo motivo dado.
    fn not_writable(checkout: CheckoutId, reason: String) -> Self;
    /// A escrita deixou o caminho para o próximo sync.
    fn postponed(checkout: CheckoutId, postponed: Postponed) -> Self;
}

impl DiskWarning for SyncWarning {
    fn not_writable(_checkout: CheckoutId, reason: String) -> Self {
        Self::NotWritable { reason }
    }

    fn postponed(checkout: CheckoutId, postponed: Postponed) -> Self {
        Self::Postponed {
            checkout,
            path: PathBuf::from(postponed.path),
            reason: postponed.reason,
        }
    }
}

/// Escreve no disco do checkout os `files` da linha do tempo, nos heads `heads`, se ele aceita
/// escrita, e devolve os avisos: o checkout sem escrita, ou cada caminho que ficou para o próximo
/// sync. Sem `files`, não há o que escrever, e só a falta de escrita vira aviso.
pub fn write_disk<W: DiskWarning>(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    tree: TreeId,
    heads: &Heads,
    files: Option<&[File]>,
) -> Result<Vec<W>, DbError> {
    let root = checkout_root(tx, checkout)?;
    if let Err(error) = trama_sync::check_writable(&root) {
        return Ok(vec![W::not_writable(checkout, error.to_string())]);
    }
    let Some(files) = files else {
        return Ok(Vec::new());
    };
    let postponed = export(tx, checkout, tree, heads, files)?;
    Ok(postponed
        .into_iter()
        .map(|postponed| W::postponed(checkout, postponed))
        .collect())
}

/// O índice depois de tirar `removed` e gravar `upserted`.
fn updated(
    index: Vec<IndexEntry>,
    upserted: Vec<IndexEntry>,
    removed: &[String],
) -> Vec<IndexEntry> {
    let mut by_path: HashMap<String, IndexEntry> = index
        .into_iter()
        .map(|entry| (entry.path.clone(), entry))
        .collect();
    for path in removed {
        by_path.remove(path);
    }
    for entry in upserted {
        by_path.insert(entry.path.clone(), entry);
    }
    by_path.into_values().collect()
}

/// Os heads que o disco de cada arquivo reflete, por caminho, quando a escrita o pulou e ele ficou
/// atrás dos heads da montagem.
pub fn read_behind(
    conn: &Connection,
    checkout: CheckoutId,
) -> Result<HashMap<String, Heads>, DbError> {
    let mut statement =
        conn.prepare("SELECT path, heads FROM mount_files_behind WHERE checkout_id = ?1")?;
    let rows = statement.query_map([checkout.as_bytes()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    rows.map(|row| {
        let (path, heads) = row?;
        Ok((path, Heads::from_bytes(&heads)?))
    })
    .collect()
}

fn write_behind(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    behind: &HashMap<String, Heads>,
) -> Result<(), DbError> {
    let owner = checkout.as_bytes();
    tx.execute(
        "DELETE FROM mount_files_behind WHERE checkout_id = ?1",
        [owner],
    )?;
    let bytes: Vec<(&String, Vec<u8>)> = behind
        .iter()
        .map(|(path, heads)| (path, heads.to_bytes()))
        .collect();
    let rows: Vec<[&dyn ToSql; 3]> = bytes
        .iter()
        .map(|(path, heads)| [owner as &dyn ToSql, *path, heads])
        .collect();
    batch::insert(
        tx,
        "mount_files_behind",
        ["checkout_id", "path", "heads"],
        "",
        &rows,
    )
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
    /// último sync e depois escrevem no disco o que a linha do tempo tem que o disco ainda não
    /// tem, como o resultado de um merge que esperava o diretório aceitar escrita. A escrita nunca
    /// sobrescreve um arquivo que mudou depois do último sync; ele fica para o próximo, com
    /// [`SyncWarning::Postponed`]. Nada fica gravado se o disco não pôde ser lido. Num checkout sem
    /// escrita, o sync só importa e devolve [`SyncWarning::NotWritable`].
    ///
    /// A escrita no disco e o commit do banco não são uma operação só: se o processo cair entre os
    /// dois, o banco fica como antes do sync, e o sync seguinte lê o que foi escrito como edição
    /// da pessoa, a partir dos heads que o disco refletia.
    ///
    /// A árvore do checkout deixa de fora toda pasta dentro dele que é checkout de qualquer
    /// workspace, e a escrita não entra nela: o arquivo da linha do tempo que cai lá fica adiado
    /// com [`PostponeReason::Excluded`]. O sync do checkout da raiz de um workspace roda também o
    /// sync dos checkouts do mesmo workspace que ficam dentro dela, como os dos repositórios
    /// internos, cada um na própria transação, depois do sync da raiz. Um checkout desses
    /// indisponível, ou cujo disco não pôde ser lido, fica de fora com
    /// [`SyncWarning::RepositorySkipped`], sem parar os outros.
    pub fn sync_checkout(&mut self, checkout: CheckoutId) -> Result<Synced, DbError> {
        self.sync_inner(checkout, None)
    }

    pub(crate) fn sync_inner(
        &mut self,
        checkout: CheckoutId,
        turn: Option<(TurnId, TurnMoment)>,
    ) -> Result<Synced, DbError> {
        let (mut synced, inner) = self.sync_alone(checkout, turn)?;
        for repository in inner {
            match self.sync_alone(repository, turn) {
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

    /// Como [`Db::sync_checkout`], sem o sync dos checkouts que ficam dentro dele, como os
    /// worktrees de um checkout isolado, que guardam as edições no git.
    pub fn sync_only(&mut self, checkout: CheckoutId) -> Result<Synced, DbError> {
        Ok(self.sync_alone(checkout, None)?.0)
    }

    /// O sync de um checkout só, numa transação; devolve também os checkouts do mesmo workspace
    /// que ficam dentro dele.
    pub(crate) fn sync_alone(
        &mut self,
        checkout: CheckoutId,
        turn: Option<(TurnId, TurnMoment)>,
    ) -> Result<(Synced, Vec<CheckoutId>), DbError> {
        let redactions = turn.map(|_| self.redactions.clone());
        self.write(|tx, clock| {
            let now = clock.now();
            let ImportedMount {
                timeline,
                tree,
                inner,
            } = import_mount(tx, checkout, now, redactions.as_ref())?;
            let heads = trees::heads(tx, timeline.id)?;
            if let Some((turn, moment)) = turn {
                let at = crate::turn_versions::At { turn, moment, now };
                crate::turn_versions::record(tx, at, checkout, timeline.id, &heads)?;
            }
            let files = pending_export(tx, checkout, timeline.tree_id, &heads, tree)?;
            let warnings = write_disk(tx, checkout, timeline.tree_id, &heads, files.as_deref())?;
            let synced = Synced {
                timeline: trees::timeline(tx, timeline.id)?,
                warnings,
            };
            Ok((synced, inner))
        })
    }
}

struct ImportedMount {
    timeline: Timeline,
    tree: Option<Document>,
    inner: Vec<CheckoutId>,
}

fn import_mount(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    now: Timestamp,
    redactions: Option<&Redactions>,
) -> Result<ImportedMount, DbError> {
    ensure_available(tx, checkout)?;
    let (mut tree, timeline) = if let Some(timeline) = trees::mounted(tx, checkout)? {
        (None, timeline)
    } else {
        let (tree, timeline) = create_mount(tx, checkout, trees::actor(tx)?, now)?;
        (Some(tree), timeline)
    };
    let pending = read_import(tx, checkout, redactions)?;
    if pending.import.edits.is_empty() {
        write_index(tx, checkout, &pending.import.upserted, &[])?;
    } else {
        let mut document = load_document(tx, timeline.tree_id, tree)?;
        persist_import(
            tx,
            &mut document,
            checkout,
            &timeline,
            now,
            pending.index,
            pending.import,
        )?;
        tree = Some(document);
    }
    Ok(ImportedMount {
        timeline,
        tree,
        inner: pending.inner,
    })
}

/// O disco já reflete a linha do tempo, a não ser depois de um merge ou de uma escrita
/// que pulou arquivos.
fn pending_export(
    tx: &Transaction<'_>,
    checkout: CheckoutId,
    tree: TreeId,
    heads: &Heads,
    document: Option<Document>,
) -> Result<Option<Vec<File>>, DbError> {
    if trees::disk_heads(tx, checkout)? != *heads
        || !read_behind(tx, checkout)?.is_empty()
        || trees::unwritten(tx, checkout)?
    {
        Ok(Some(load_document(tx, tree, document)?.files(heads)?))
    } else {
        Ok(None)
    }
}

fn load_document(
    tx: &Transaction<'_>,
    tree: TreeId,
    document: Option<Document>,
) -> Result<Document, DbError> {
    match document {
        Some(document) => Ok(document),
        None => trees::load(tx, tree, trees::actor(tx)?),
    }
}

fn apply_import(
    tree: &mut Document,
    edits: Vec<Edit>,
    disk: &Heads,
    base: &mut HashMap<FileId, Heads>,
    heads: &mut Heads,
    info: CommitInfo<'_>,
) -> Result<(Heads, Vec<trama_sync::Change>), DbError> {
    let mut groups: Vec<(Heads, Vec<Edit>)> = Vec::new();
    for edit in edits {
        let at = base.get(&edit.file()).unwrap_or(disk);
        match groups.iter_mut().find(|(heads, _)| heads == at) {
            Some((_, edits)) => edits.push(edit),
            None => groups.push((at.clone(), vec![edit])),
        }
    }
    let mut disk_after = disk.clone();
    let mut changes = Vec::new();
    for (at, edits) in groups {
        let Some(commit) = tree.apply(&at, &edits, info)? else {
            continue;
        };
        *heads = tree.union(heads, &commit.heads)?;
        if at == *disk {
            disk_after = commit.heads.clone();
        }
        for edit in &edits {
            base.insert(edit.file(), commit.heads.clone());
        }
        changes.push(commit.change);
    }
    Ok((disk_after, changes))
}

/// The reason a path waits for the next sync, as its text: the serializable form of a sync
/// warning keeps what the person reads, and comes back as [`PostponeReason::Failed`].
mod postpone_reason {
    use serde::{Deserialize, Deserializer, Serializer};
    use trama_sync::PostponeReason;

    pub fn serialize<S: Serializer>(
        reason: &PostponeReason,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serializer.collect_str(reason)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<PostponeReason, D::Error> {
        String::deserialize(deserializer).map(PostponeReason::Failed)
    }
}
