//! O checkout isolado de uma thread (#129, K09 a K19 e K38, ADR 0008): a cópia que o Trama cria
//! para uma thread só, a partir do checkout de origem, e as peças dela.
//!
//! O banco guarda o vínculo da thread com o checkout de origem, as peças da cópia e o que o agente
//! já recebeu. Quem cria a cópia no disco, roda o git e decide os avisos é o runtime; o banco
//! monta, mescla e desmonta as peças que são linhas do tempo.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, ToSql, Transaction, params};
use trama_core::{CheckoutId, FileId, LeaseOwnerId, ThreadId, TimelineId, Timestamp, TurnId};
use trama_sync::{Content, Heads};

use crate::stored::unknown;
use crate::threads::load_thread;
use crate::{Db, DbError, Merged, batch, trees};

/// Como uma peça da cópia nasceu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationKind {
    /// Um git worktree numa branch própria.
    Git,
    /// Uma linha do tempo montada, numa pasta sem git ou nos arquivos soltos da raiz.
    Timeline,
}

impl IsolationKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Git => "git",
            Self::Timeline => "timeline",
        }
    }

    fn parse(text: &str) -> Result<Self, DbError> {
        match text {
            "git" => Ok(Self::Git),
            "timeline" => Ok(Self::Timeline),
            other => Err(unknown("isolated_checkouts.kind", other)),
        }
    }
}

/// Uma peça da cópia isolada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IsolatedPiece {
    /// Onde a peça fica na cópia: vazio na raiz, o caminho de um repositório interno ou o apelido
    /// de um membro.
    pub label: String,
    /// O checkout de origem da peça.
    pub origin: CheckoutId,
    /// O checkout da peça, enquanto a cópia existe.
    pub checkout: Option<CheckoutId>,
    /// A pasta da peça.
    pub root: PathBuf,
    pub kind: IsolationKind,
    /// A branch do worktree.
    pub branch: Option<String>,
    /// A linha do tempo montada na peça.
    pub timeline: Option<TimelineId>,
    pub created_at: Timestamp,
    /// Quando a cópia foi recolhida; a branch ou a linha do tempo ficam.
    pub removed_at: Option<Timestamp>,
}

/// O checkout isolado de uma thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub thread: ThreadId,
    /// O checkout de onde a cópia nasceu e para onde as edições voltam.
    pub origin: CheckoutId,
    /// A pasta da cópia.
    pub root: PathBuf,
    /// As peças, pela ordem do rótulo: a raiz primeiro.
    pub pieces: Vec<IsolatedPiece>,
    pub created_at: Timestamp,
    /// Quando a cópia foi recolhida.
    pub removed_at: Option<Timestamp>,
}

impl Isolation {
    /// Se a cópia ainda existe.
    pub const fn is_live(&self) -> bool {
        self.removed_at.is_none()
    }
}

/// The family being deleted and the isolated checkouts to inspect before deleting it.
#[derive(Debug, PartialEq, Eq)]
pub struct FamilyIsolations {
    pub threads: Vec<ThreadId>,
    pub checkouts: Vec<(Isolation, Option<Timestamp>)>,
}

/// Unmerged timeline pieces and the heads of both sides in the same read snapshot.
#[derive(Debug)]
pub struct UnmergedTimelines {
    pub pending: HashMap<ThreadId, BTreeSet<String>>,
    pub heads: HashMap<TimelineId, Vec<u8>>,
}

/// Uma peça a gravar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPiece {
    pub label: String,
    pub origin: CheckoutId,
    pub checkout: CheckoutId,
    pub root: PathBuf,
    pub kind: IsolationKind,
    pub branch: Option<String>,
    pub timeline: Option<TimelineId>,
}

/// O merge de uma peça pela linha do tempo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TimelineMerge {
    pub merged: Merged,
    /// Os arquivos que a cópia e a origem mudaram desde o último merge, pelo caminho na origem:
    /// as edições no mesmo texto se juntam sem marcador (E05), e a pessoa os revisa.
    pub both: Vec<PathBuf>,
}

const PIECE_COLUMNS: &str = "label, origin_checkout_id, checkout_id, root_path, kind, branch, \
                             timeline_id, created_at, removed_at";

fn read_piece(row: &rusqlite::Row<'_>) -> Result<IsolatedPiece, DbError> {
    read_piece_from(row, 0)
}

/// Uma peça nas colunas de [`PIECE_COLUMNS`], a partir da coluna `at`.
fn read_piece_from(row: &rusqlite::Row<'_>, at: usize) -> Result<IsolatedPiece, DbError> {
    let kind: String = row.get(at + 4)?;
    Ok(IsolatedPiece {
        label: row.get(at)?,
        origin: CheckoutId::from_bytes(&row.get::<_, Vec<u8>>(at + 1)?)?,
        checkout: row
            .get::<_, Option<Vec<u8>>>(at + 2)?
            .map(|bytes| CheckoutId::from_bytes(&bytes))
            .transpose()?,
        root: PathBuf::from(row.get::<_, String>(at + 3)?),
        kind: IsolationKind::parse(&kind)?,
        branch: row.get(at + 5)?,
        timeline: row
            .get::<_, Option<Vec<u8>>>(at + 6)?
            .map(|bytes| TimelineId::from_bytes(&bytes))
            .transpose()?,
        created_at: Timestamp::from_millis(row.get(at + 7)?),
        removed_at: row
            .get::<_, Option<i64>>(at + 8)?
            .map(Timestamp::from_millis),
    })
}

fn pieces(conn: &Connection, thread: ThreadId) -> Result<Vec<IsolatedPiece>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {PIECE_COLUMNS} FROM isolated_checkouts WHERE thread_id = ?1 ORDER BY label"
    ))?;
    let mut rows = statement.query([thread.as_bytes()])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        found.push(read_piece(row)?);
    }
    Ok(found)
}

/// As peças das threads, pela thread, numa leitura só.
fn pieces_of(
    conn: &Connection,
    threads: &[ThreadId],
) -> Result<HashMap<ThreadId, Vec<IsolatedPiece>>, DbError> {
    let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    let rows = batch::select(
        conn,
        &format!(
            "SELECT thread_id, {PIECE_COLUMNS} FROM isolated_checkouts
             WHERE thread_id IN ({{list}}) ORDER BY label"
        ),
        &[],
        &values,
        |row| Ok((row.get::<_, Vec<u8>>(0)?, read_piece_from(row, 1))),
    )?;
    let mut found: HashMap<ThreadId, Vec<IsolatedPiece>> = HashMap::new();
    for (thread, piece) in rows {
        found
            .entry(ThreadId::from_bytes(&thread)?)
            .or_default()
            .push(piece?);
    }
    Ok(found)
}

/// O checkout isolado da thread, vivo ou recolhido, se ela já teve um.
pub fn isolation_of(conn: &Connection, thread: ThreadId) -> Result<Option<Isolation>, DbError> {
    let row: Option<(Vec<u8>, String, i64, Option<i64>)> = conn
        .query_row(
            "SELECT origin_checkout_id, root_path, created_at, removed_at FROM thread_isolations
             WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    row.map(|(origin, root, created_at, removed_at)| {
        Ok(Isolation {
            thread,
            origin: CheckoutId::from_bytes(&origin)?,
            root: PathBuf::from(root),
            pieces: pieces(conn, thread)?,
            created_at: Timestamp::from_millis(created_at),
            removed_at: removed_at.map(Timestamp::from_millis),
        })
    })
    .transpose()
}

/// Os arquivos de uma linha do tempo nos heads dados, por id: o caminho, o bit de execução e o
/// conteúdo.
type Snapshot = HashMap<FileId, (String, bool, Content)>;

fn snapshot(document: &trama_sync::Tree, heads: &Heads) -> Result<Snapshot, DbError> {
    Ok(document
        .files(heads)?
        .into_iter()
        .map(|file| (file.id, (file.path, file.executable, file.content)))
        .collect())
}

/// Os arquivos que mudaram de `before` para `after`: criados, apagados, movidos ou editados.
fn changed(before: &Snapshot, after: &Snapshot) -> BTreeSet<FileId> {
    let mut ids: BTreeSet<FileId> = BTreeSet::new();
    for (id, file) in after {
        if before.get(id) != Some(file) {
            ids.insert(*id);
        }
    }
    ids.extend(before.keys().filter(|id| !after.contains_key(id)).copied());
    ids
}

/// Desmonta os checkouts das peças e apaga cada um quando nada mais o usa: a árvore que nasceu
/// nele, como a de um worktree que um turno de agente externo sincronizou, o segura. Em lote.
fn drop_checkouts_in(tx: &Transaction<'_>, checkouts: &[CheckoutId]) -> Result<(), DbError> {
    let ids: Vec<&[u8; 16]> = checkouts.iter().map(CheckoutId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    for statement in [
        "DELETE FROM mount_files_behind WHERE checkout_id IN ({list})",
        "DELETE FROM mount_files WHERE checkout_id IN ({list})",
        "DELETE FROM mounts WHERE checkout_id IN ({list})",
        "DELETE FROM checkouts WHERE id IN ({list})
         AND NOT EXISTS (SELECT 1 FROM trees WHERE trees.checkout_id = checkouts.id)
         AND NOT EXISTS (SELECT 1 FROM threads WHERE threads.checkout_id = checkouts.id)",
    ] {
        batch::execute(tx, statement, &[], &values)?;
    }
    Ok(())
}

pub fn timeline_heads_in(
    tx: &Transaction<'_>,
    timelines: &[TimelineId],
) -> Result<HashMap<TimelineId, Vec<u8>>, DbError> {
    let ids: Vec<&[u8; 16]> = timelines.iter().map(TimelineId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    batch::select(
        tx,
        "SELECT id, heads FROM timelines WHERE id IN ({list})",
        &[],
        &values,
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )?
    .into_iter()
    .map(|(id, heads)| Ok((TimelineId::from_bytes(&id)?, heads)))
    .collect()
}

pub fn family_isolations_in(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<FamilyIsolations, DbError> {
    load_thread(tx, thread)?;
    let threads = crate::threads::family(tx, thread)?;
    let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    crate::threads::check_family_idle(tx, &values)?;
    let rows = batch::select(
        tx,
        "SELECT thread_id, origin_checkout_id, root_path, thread_isolations.created_at,
                removed_at, last_prompted_at
         FROM thread_isolations JOIN threads ON threads.id = thread_id
         WHERE thread_id IN ({list})",
        &[],
        &values,
        |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
            ))
        },
    )?;
    let mut pieces = pieces_of(tx, &threads)?;
    let mut by_thread = HashMap::new();
    for (id, origin, root, created_at, removed_at, prompted) in rows {
        let id = ThreadId::from_bytes(&id)?;
        let isolation = Isolation {
            thread: id,
            origin: CheckoutId::from_bytes(&origin)?,
            root: PathBuf::from(root),
            pieces: pieces.remove(&id).unwrap_or_default(),
            created_at: Timestamp::from_millis(created_at),
            removed_at: removed_at.map(Timestamp::from_millis),
        };
        by_thread.insert(id, (isolation, prompted.map(Timestamp::from_millis)));
    }
    let checkouts = threads
        .iter()
        .filter_map(|id| by_thread.remove(id))
        .collect();
    Ok(FamilyIsolations { threads, checkouts })
}

pub fn discard_family_checkouts(
    tx: &Transaction<'_>,
    family: &FamilyIsolations,
) -> Result<(), DbError> {
    let pieces = || family.checkouts.iter().flat_map(|(copy, _)| &copy.pieces);
    let checkouts: Vec<_> = pieces().filter_map(|piece| piece.checkout).collect();
    drop_checkouts_in(tx, &checkouts)?;

    let timelines: Vec<_> = pieces()
        .filter_map(|piece| piece.timeline.as_ref())
        .collect();
    let values: Vec<&dyn ToSql> = timelines
        .iter()
        .map(|id| id.as_bytes() as &dyn ToSql)
        .collect();
    batch::execute(
        tx,
        "UPDATE timelines SET archived = 1 WHERE id IN ({list})
         AND NOT EXISTS (SELECT 1 FROM mounts WHERE mounts.timeline_id = timelines.id)",
        &[],
        &values,
    )?;
    Ok(())
}

enum CopyTarget {
    Existing,
    Remount,
    FirstTurn(TurnId, LeaseOwnerId),
}

fn check_turn_lease(
    tx: &Transaction<'_>,
    turn: TurnId,
    owner: LeaseOwnerId,
    now: Timestamp,
) -> Result<(), DbError> {
    let open = crate::turns::load_turn(tx, turn)?.state.is_open();
    let leased = crate::leases::lease_of(tx, turn)?
        .is_some_and(|lease| lease.owner == owner && lease.expires_at >= now);
    if open && leased {
        Ok(())
    } else {
        Err(DbError::LeaseLost {
            turn: turn.to_string(),
        })
    }
}

impl Db {
    /// Grava o checkout isolado da thread: o checkout de origem, a pasta da cópia e as peças. Com
    /// `works_in`, a thread passa a trabalhar nesse checkout, a raiz da cópia; sem ele, como na
    /// raiz de um workspace virtual, ela fica no checkout que tem, e o escopo dela troca cada
    /// membro pela peça com o apelido dele.
    ///
    /// Uma cópia recolhida antes dá lugar à nova; as peças dela com o mesmo rótulo também.
    pub fn record_isolation(
        &mut self,
        thread: ThreadId,
        origin: CheckoutId,
        root: &Path,
        works_in: Option<CheckoutId>,
        new: &[NewPiece],
    ) -> Result<Isolation, DbError> {
        self.record_copy(thread, origin, root, works_in, new, CopyTarget::Existing)
    }

    /// Records a remounted checkout and makes its thread visible in the same write.
    pub fn record_remounted_isolation(
        &mut self,
        thread: ThreadId,
        origin: CheckoutId,
        root: &Path,
        works_in: Option<CheckoutId>,
        new: &[NewPiece],
    ) -> Result<Isolation, DbError> {
        self.record_copy(thread, origin, root, works_in, new, CopyTarget::Remount)
    }

    /// Publishes the first turn's copy while the turn still belongs to its executor.
    pub fn record_first_turn_isolation(
        &mut self,
        (turn, owner): (TurnId, LeaseOwnerId),
        origin: CheckoutId,
        root: &Path,
        works_in: Option<CheckoutId>,
        new: &[NewPiece],
    ) -> Result<Isolation, DbError> {
        let thread = self.turn(turn)?.thread_id;
        self.record_copy(
            thread,
            origin,
            root,
            works_in,
            new,
            CopyTarget::FirstTurn(turn, owner),
        )
    }

    fn record_copy(
        &mut self,
        thread: ThreadId,
        origin: CheckoutId,
        root: &Path,
        works_in: Option<CheckoutId>,
        new: &[NewPiece],
        target: CopyTarget,
    ) -> Result<Isolation, DbError> {
        let root = crate::workspaces::path_text(root)?.to_owned();
        self.write(|tx, clock| {
            let found = load_thread(tx, thread)?;
            let now = clock.now();
            if let CopyTarget::FirstTurn(turn, owner) = target {
                check_turn_lease(tx, turn, owner, now)?;
            }
            if crate::children::shared_checkout_working(tx, thread, now)? {
                return Err(DbError::ThreadRunning {
                    thread: thread.to_string(),
                });
            }
            if matches!(target, CopyTarget::Remount) {
                crate::threads::claim_version(tx, thread, found.mutation_version, now)?;
                tx.execute(
                    "UPDATE threads SET archived = 0 WHERE id = ?1",
                    [thread.as_bytes()],
                )?;
            }
            let now = now.as_millis();
            if let Some(checkout) = works_in {
                crate::children::move_checkout(tx, thread, checkout)?;
            }
            tx.execute(
                "INSERT INTO thread_isolations
                     (thread_id, origin_checkout_id, root_path, created_at, removed_at)
                 VALUES (?1, ?2, ?3, ?4, NULL)
                 ON CONFLICT (thread_id) DO UPDATE SET
                     origin_checkout_id = excluded.origin_checkout_id,
                     root_path = excluded.root_path,
                     created_at = excluded.created_at,
                     removed_at = NULL",
                params![thread.as_bytes(), origin.as_bytes(), root, now],
            )?;
            insert_pieces(tx, thread, new, now)?;
            crate::fork::publish(tx, thread)?;
            isolation_of(tx, thread)?.ok_or_else(|| DbError::NotFound {
                entity: "checkout isolado",
                id: thread.to_string(),
            })
        })
    }

    /// Os checkouts registrados com as raízes dadas, de qualquer workspace, pela raiz, numa leitura
    /// só: o mais antigo de cada raiz.
    pub fn checkouts_at(&self, roots: &[PathBuf]) -> Result<HashMap<PathBuf, CheckoutId>, DbError> {
        let texts: Vec<String> = roots
            .iter()
            .map(|root| crate::workspaces::path_text(root).map(str::to_owned))
            .collect::<Result<_, _>>()?;
        self.read(|tx| {
            let values: Vec<&dyn ToSql> = texts.iter().map(|text| text as &dyn ToSql).collect();
            let rows = batch::select(
                tx,
                "SELECT root_path, id FROM checkouts WHERE root_path IN ({list})
                 ORDER BY created_at DESC",
                &[],
                &values,
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )?;
            let mut found = HashMap::new();
            // Da mais nova para a mais antiga: a mais antiga de cada raiz fica.
            for (root, id) in rows {
                found.insert(PathBuf::from(root), CheckoutId::from_bytes(&id)?);
            }
            Ok(found)
        })
    }

    /// A raiz do checkout registrado, de qualquer workspace, mais próximo que contém `dir` ou é
    /// ele, pelo caminho canônico. Uma remontagem pode reutilizar a raiz exata que foi arquivada.
    pub fn enclosing_checkout(
        &self,
        dir: &Path,
        remount: Option<&Path>,
    ) -> Result<Option<PathBuf>, DbError> {
        let (dir, _) = crate::workspaces::target_path(dir)?;
        self.read(|tx| {
            let mut statement = tx.prepare("SELECT root_path FROM checkouts")?;
            let roots = statement
                .query_map([], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            Ok(roots
                .into_iter()
                .map(PathBuf::from)
                .filter(|root| dir.starts_with(root))
                .filter(|root| *root != dir || remount != Some(root.as_path()))
                .max_by_key(|root| root.components().count()))
        })
    }

    /// Desmonta e apaga os checkouts de uma cópia que não chegou a ser gravada, os de dentro
    /// primeiro.
    pub fn drop_checkouts(&mut self, checkouts: &[CheckoutId]) -> Result<(), DbError> {
        self.write(|tx, _| drop_checkouts_in(tx, checkouts))
    }

    /// O checkout isolado da thread, vivo ou recolhido, se ela já teve um.
    pub fn isolation(&self, thread: ThreadId) -> Result<Option<Isolation>, DbError> {
        self.read(|tx| isolation_of(tx, thread))
    }

    /// The live copy the thread works in, including the copy it shares with its parent.
    pub fn working_isolation(&self, thread: ThreadId) -> Result<Option<Isolation>, DbError> {
        self.read(|tx| {
            let owner = crate::children::checkout_owner(tx, thread)?;
            Ok(isolation_of(tx, owner)?.filter(Isolation::is_live))
        })
    }

    /// The isolated checkouts, live or removed, of the thread and of the threads deleting it
    /// takes along, such as its forks (#142), each with the last prompt of its thread; the
    /// thread's own first.
    pub fn family_isolations(&self, thread: ThreadId) -> Result<FamilyIsolations, DbError> {
        self.read(|tx| family_isolations_in(tx, thread))
    }

    /// Os checkouts isolados vivos de todas as threads da instância, do mais antigo para o mais
    /// novo.
    pub fn live_isolations(&self) -> Result<Vec<Isolation>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT thread_id, origin_checkout_id, root_path, created_at FROM thread_isolations
                 WHERE removed_at IS NULL ORDER BY created_at, thread_id",
            )?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let threads: Vec<ThreadId> = rows
                .iter()
                .map(|(thread, ..)| ThreadId::from_bytes(thread))
                .collect::<Result<_, _>>()?;
            let mut pieces = pieces_of(tx, &threads)?;
            rows.into_iter()
                .zip(threads)
                .map(|((_, origin, root, created_at), thread)| {
                    Ok(Isolation {
                        thread,
                        origin: CheckoutId::from_bytes(&origin)?,
                        root: PathBuf::from(root),
                        pieces: pieces.remove(&thread).unwrap_or_default(),
                        created_at: Timestamp::from_millis(created_at),
                        removed_at: None,
                    })
                })
                .collect()
        })
    }

    /// O checkout de origem de cada thread com checkout isolado vivo, para o `--continue` achá-la
    /// a partir da pasta original (K14).
    pub fn isolation_origins(&self) -> Result<HashMap<ThreadId, CheckoutId>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT thread_id, origin_checkout_id FROM thread_isolations
                 WHERE removed_at IS NULL",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            rows.map(|row| {
                let (thread, origin) = row?;
                Ok((
                    ThreadId::from_bytes(&thread)?,
                    CheckoutId::from_bytes(&origin)?,
                ))
            })
            .collect()
        })
    }

    /// Recolhe a cópia no banco: desmonta e apaga o checkout de cada peça, e a thread volta ao
    /// checkout de origem. As peças ficam, recolhidas, com a branch ou a linha do tempo.
    ///
    /// A conferência e o recolhimento vão na mesma transação, e nada muda quando a cópia voltou
    /// a ser usada desde que quem recolhe a olhou: uma thread, ou uma filha dela, com um turno
    /// aberto de reserva viva, ou um prompt depois de `seen`, o último que quem recolhe viu, como
    /// o de um turno que abriu e fechou entre a conferência do que falta mesclar e o recolhimento.
    /// Devolve se recolheu.
    pub fn drop_isolation(
        &mut self,
        thread: ThreadId,
        seen: Option<Timestamp>,
    ) -> Result<bool, DbError> {
        let now = self.now();
        self.write(|tx, clock| {
            let loaded = load_thread(tx, thread)?;
            if crate::open_turns::family_working(tx, thread, now)?
                || loaded.last_prompted_at != seen
            {
                return Ok(false);
            }
            let Some(isolation) = isolation_of(tx, thread)? else {
                return Ok(true);
            };
            let now = clock.now().as_millis();
            let current = loaded.checkout_id;
            let pieces_checkouts: Vec<CheckoutId> = isolation
                .pieces
                .iter()
                .filter_map(|piece| piece.checkout)
                .collect();
            if pieces_checkouts.contains(&current) {
                crate::children::move_checkout(tx, thread, isolation.origin)?;
            }
            drop_checkouts_in(tx, &pieces_checkouts)?;
            tx.execute(
                "UPDATE isolated_checkouts SET checkout_id = NULL,
                     removed_at = coalesce(removed_at, ?2)
                 WHERE thread_id = ?1",
                params![thread.as_bytes(), now],
            )?;
            tx.execute(
                "UPDATE thread_isolations SET removed_at = ?2 WHERE thread_id = ?1",
                params![thread.as_bytes(), now],
            )?;
            Ok(true)
        })
    }

    /// A raiz de cada checkout, na ordem dada, numa leitura só.
    pub fn checkout_roots(&self, checkouts: &[CheckoutId]) -> Result<Vec<PathBuf>, DbError> {
        let ids: Vec<&[u8; 16]> = checkouts.iter().map(CheckoutId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            let found: HashMap<Vec<u8>, String> = batch::select(
                tx,
                "SELECT id, root_path FROM checkouts WHERE id IN ({list})",
                &[],
                &values,
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .into_iter()
            .collect();
            checkouts
                .iter()
                .map(|checkout| {
                    found
                        .get(checkout.as_bytes().as_slice())
                        .map(PathBuf::from)
                        .ok_or_else(|| DbError::NotFound {
                            entity: "checkout",
                            id: checkout.to_string(),
                        })
                })
                .collect()
        })
    }

    /// Os rótulos das peças sem git que têm trabalho fora da origem, por thread.
    pub fn timelines_unmerged(
        &self,
        threads: &[ThreadId],
    ) -> Result<HashMap<ThreadId, BTreeSet<String>>, DbError> {
        self.inspect_unmerged_timelines(threads)
            .map(|state| state.pending)
    }

    /// Reads the losses and the heads together so deletion can recheck the same state.
    pub fn inspect_unmerged_timelines(
        &self,
        threads: &[ThreadId],
    ) -> Result<UnmergedTimelines, DbError> {
        let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            let rows = batch::select(
                tx,
                "SELECT ic.thread_id, ic.label, fork.tree_id, fork.heads, origin.heads,
                        fork.id, origin.id
                 FROM isolated_checkouts ic
                 JOIN timelines fork ON fork.id = ic.timeline_id
                 JOIN mounts m ON m.checkout_id = ic.origin_checkout_id
                 JOIN timelines origin ON origin.id = m.timeline_id
                 WHERE ic.kind = 'timeline' AND ic.thread_id IN ({list})",
                &[],
                &values,
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, Vec<u8>>(3)?,
                        row.get::<_, Vec<u8>>(4)?,
                        row.get::<_, Vec<u8>>(5)?,
                        row.get::<_, Vec<u8>>(6)?,
                    ))
                },
            )?;
            let actor = trees::actor(tx)?;
            let mut documents: HashMap<Vec<u8>, trama_sync::Tree> = HashMap::new();
            let mut pending: HashMap<ThreadId, BTreeSet<String>> = HashMap::new();
            let mut heads = HashMap::new();
            for (thread, label, tree, fork, origin, fork_id, origin_id) in rows {
                if !documents.contains_key(&tree) {
                    let id = trama_core::TreeId::from_bytes(&tree)?;
                    documents.insert(tree.clone(), trees::load(tx, id, actor)?);
                }
                let document = &documents[&tree];
                let origin_state = Heads::from_bytes(&origin)?;
                let union = document.union(&origin_state, &Heads::from_bytes(&fork)?)?;
                heads.insert(TimelineId::from_bytes(&fork_id)?, fork);
                heads.insert(TimelineId::from_bytes(&origin_id)?, origin);
                if !document.same_state(&union, &origin_state)? {
                    pending
                        .entry(ThreadId::from_bytes(&thread)?)
                        .or_default()
                        .insert(label);
                }
            }
            Ok(UnmergedTimelines { pending, heads })
        })
    }

    /// Mescla a linha do tempo da peça na que o checkout de origem monta, como
    /// [`Db::merge_timeline`], e diz quais arquivos os dois lados mudaram desde o último merge da
    /// peça, que passa a ser este. Antes, o disco da cópia e o da origem entram nas linhas do tempo
    /// por um sync; um checkout indisponível fica para o aviso do merge.
    pub fn merge_isolated(
        &mut self,
        thread: ThreadId,
        label: &str,
    ) -> Result<TimelineMerge, DbError> {
        self.merge_isolated_into(thread, label, None)
    }

    /// Merges a subthread's timeline into a piece of its parent's live checkout.
    pub fn merge_isolated_into(
        &mut self,
        thread: ThreadId,
        label: &str,
        destination: Option<CheckoutId>,
    ) -> Result<TimelineMerge, DbError> {
        let piece = self
            .read(|tx| pieces(tx, thread))?
            .into_iter()
            .find(|piece| piece.label == label)
            .ok_or_else(|| DbError::NotFound {
                entity: "peça do checkout isolado",
                id: label.to_owned(),
            })?;
        for checkout in piece
            .checkout
            .into_iter()
            .chain([destination.unwrap_or(piece.origin)])
        {
            // Um checkout indisponível fica de fora, e o merge avisa.
            let _ = self.sync_only(checkout);
        }
        // A leitura das marcas, o merge e a gravação das marcas novas vão numa transação só: uma
        // edição que chega no meio não passa a contar como mesclada.
        self.write(|tx, clock| {
            let (fork, origin) = timelines_of(tx, thread, label)?;
            let origin = match destination {
                Some(checkout) => trees::mounted(tx, checkout)?.map(|timeline| timeline.id),
                None => origin,
            }
            .ok_or_else(|| DbError::NotFound {
                entity: "linha do tempo do checkout de origem",
                id: label.to_owned(),
            })?;
            let (fork_mark, origin_mark): (Option<Vec<u8>>, Option<Vec<u8>>) = tx.query_row(
                "SELECT fork_mark, origin_mark FROM isolated_checkouts
                 WHERE thread_id = ?1 AND label = ?2",
                params![thread.as_bytes(), label],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let both = both_changed(tx, (fork, origin), fork_mark, origin_mark)?;
            let merged = crate::merge::merge_in(tx, clock, fork, origin)?;
            if destination.is_none() {
                tx.execute(
                    "UPDATE isolated_checkouts SET fork_mark = ?3, origin_mark = ?4
                 WHERE thread_id = ?1 AND label = ?2",
                    params![
                        thread.as_bytes(),
                        label,
                        trees::heads(tx, fork)?.to_bytes(),
                        trees::heads(tx, origin)?.to_bytes()
                    ],
                )?;
            }
            Ok(TimelineMerge { merged, both })
        })
    }

    /// O último bloco de estado com a etiqueta `tag` que a thread mandou ao agente (ADR 0007).
    pub fn state_block(&self, thread: ThreadId, tag: &str) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            Ok(tx
                .query_row(
                    "SELECT block FROM thread_state_blocks WHERE thread_id = ?1 AND tag = ?2",
                    params![thread.as_bytes(), tag],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// Grava o bloco de estado com a etiqueta `tag` que a thread mandou ao agente.
    pub fn set_state_block(
        &mut self,
        thread: ThreadId,
        tag: &str,
        block: &str,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            tx.execute(
                "INSERT INTO thread_state_blocks (thread_id, tag, block) VALUES (?1, ?2, ?3)
                 ON CONFLICT (thread_id, tag) DO UPDATE SET block = excluded.block",
                params![thread.as_bytes(), tag, block],
            )?;
            Ok(())
        })
    }

    /// O bloco `<isolated-checkout>` que a thread mandou ao agente por último.
    pub fn isolation_block(&self, thread: ThreadId) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            Ok(tx
                .query_row(
                    "SELECT block FROM thread_isolations WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?
                .flatten())
        })
    }

    /// Grava o bloco que a thread mandou ao agente.
    pub fn set_isolation_block(&mut self, thread: ThreadId, block: &str) -> Result<(), DbError> {
        self.write(|tx, _| {
            tx.execute(
                "UPDATE thread_isolations SET block = ?2 WHERE thread_id = ?1",
                params![thread.as_bytes(), block],
            )?;
            Ok(())
        })
    }

    /// Junta ao que o próximo turno leva ao agente o texto de um merge feito fora dele.
    pub fn push_isolation_pending(&mut self, thread: ThreadId, text: &str) -> Result<(), DbError> {
        self.write(|tx, _| {
            tx.execute(
                "UPDATE thread_isolations SET pending =
                     CASE WHEN pending IS NULL THEN ?2 ELSE pending || char(10) || ?2 END
                 WHERE thread_id = ?1",
                params![thread.as_bytes(), text],
            )?;
            Ok(())
        })
    }

    /// Tira e devolve o que o próximo turno leva ao agente.
    pub fn take_isolation_pending(&mut self, thread: ThreadId) -> Result<Option<String>, DbError> {
        self.write(|tx, _| {
            let pending: Option<String> = tx
                .query_row(
                    "SELECT pending FROM thread_isolations WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?
                .flatten();
            if pending.is_some() {
                tx.execute(
                    "UPDATE thread_isolations SET pending = NULL WHERE thread_id = ?1",
                    [thread.as_bytes()],
                )?;
            }
            Ok(pending)
        })
    }
}

/// Grava as peças novas da cópia em lote, cada linha do tempo com os heads de agora como as duas
/// marcas do primeiro merge.
fn insert_pieces(
    tx: &Transaction<'_>,
    thread: ThreadId,
    new: &[NewPiece],
    now: i64,
) -> Result<(), DbError> {
    let timelines: Vec<[u8; 16]> = new
        .iter()
        .filter_map(|piece| piece.timeline.map(|timeline| *timeline.as_bytes()))
        .collect();
    let values: Vec<&dyn ToSql> = timelines.iter().map(|id| id as &dyn ToSql).collect();
    let marks: HashMap<Vec<u8>, Vec<u8>> = batch::select(
        tx,
        "SELECT id, heads FROM timelines WHERE id IN ({list})",
        &[],
        &values,
        |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?)),
    )?
    .into_iter()
    .collect();
    let paths: Vec<&str> = new
        .iter()
        .map(|piece| crate::workspaces::path_text(&piece.root))
        .collect::<Result<_, _>>()?;
    let timeline_ids: Vec<Option<Vec<u8>>> = new
        .iter()
        .map(|piece| piece.timeline.map(|timeline| timeline.as_bytes().to_vec()))
        .collect();
    let piece_marks: Vec<Option<&Vec<u8>>> = timeline_ids
        .iter()
        .map(|id| id.as_ref().and_then(|id| marks.get(id)))
        .collect();
    let kinds: Vec<&str> = new.iter().map(|piece| piece.kind.as_str()).collect();
    let rows: Vec<[&dyn ToSql; 12]> = new
        .iter()
        .enumerate()
        .map(|(index, piece)| {
            [
                thread.as_bytes() as &dyn ToSql,
                piece.origin.as_bytes() as &dyn ToSql,
                piece.checkout.as_bytes() as &dyn ToSql,
                &piece.label,
                &paths[index],
                &kinds[index],
                &piece.branch,
                &timeline_ids[index],
                &piece_marks[index],
                &piece_marks[index],
                &now,
                &rusqlite::types::Null,
            ]
        })
        .collect();
    batch::rows(
        tx,
        "INSERT INTO isolated_checkouts
             (thread_id, origin_checkout_id, checkout_id, label, root_path, kind, branch,
              timeline_id, fork_mark, origin_mark, created_at, removed_at)
         VALUES {rows}
         ON CONFLICT (thread_id, label) DO UPDATE SET
             origin_checkout_id = excluded.origin_checkout_id,
             checkout_id = excluded.checkout_id,
             root_path = excluded.root_path,
             kind = excluded.kind,
             branch = excluded.branch,
             timeline_id = excluded.timeline_id,
             fork_mark = CASE WHEN isolated_checkouts.timeline_id = excluded.timeline_id
                 THEN isolated_checkouts.fork_mark ELSE excluded.fork_mark END,
             origin_mark = CASE WHEN isolated_checkouts.timeline_id = excluded.timeline_id
                 THEN isolated_checkouts.origin_mark ELSE excluded.origin_mark END,
             created_at = excluded.created_at,
             removed_at = excluded.removed_at",
        &rows,
    )
}

/// Os arquivos que a cópia e a origem mudaram desde as marcas do último merge, pelo caminho.
fn both_changed(
    tx: &Transaction<'_>,
    (fork, origin): (TimelineId, TimelineId),
    fork_mark: Option<Vec<u8>>,
    origin_mark: Option<Vec<u8>>,
) -> Result<Vec<PathBuf>, DbError> {
    let found = trees::timeline(tx, fork)?;
    let document = trees::load(tx, found.tree_id, trees::actor(tx)?)?;
    let fork_now = trees::heads(tx, fork)?;
    let origin_now = trees::heads(tx, origin)?;
    let mark = |bytes: Option<Vec<u8>>, fallback: &Heads| {
        bytes.map_or_else(|| Ok(fallback.clone()), |bytes| Heads::from_bytes(&bytes))
    };
    let fork_before = mark(fork_mark, &fork_now)?;
    let origin_before = mark(origin_mark, &fork_before)?;
    let fork_after = snapshot(&document, &fork_now)?;
    let fork_changed = changed(&snapshot(&document, &fork_before)?, &fork_after);
    let origin_after = snapshot(&document, &origin_now)?;
    let origin_changed = changed(&snapshot(&document, &origin_before)?, &origin_after);
    let both: BTreeSet<PathBuf> = fork_changed
        .intersection(&origin_changed)
        .filter_map(|id| fork_after.get(id).or_else(|| origin_after.get(id)))
        .map(|(path, _, _)| PathBuf::from(path))
        .collect();
    Ok(both.into_iter().collect())
}

/// A linha do tempo da peça e a que o checkout de origem dela monta, se monta uma.
fn timelines_of(
    conn: &Connection,
    thread: ThreadId,
    label: &str,
) -> Result<(TimelineId, Option<TimelineId>), DbError> {
    let (timeline, origin): (Option<Vec<u8>>, Vec<u8>) = conn
        .query_row(
            "SELECT timeline_id, origin_checkout_id FROM isolated_checkouts
             WHERE thread_id = ?1 AND label = ?2",
            params![thread.as_bytes(), label],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "peça do checkout isolado",
            id: label.to_owned(),
        })?;
    let timeline = timeline.ok_or_else(|| DbError::NotFound {
        entity: "linha do tempo da peça",
        id: label.to_owned(),
    })?;
    let origin = trees::mounted(conn, CheckoutId::from_bytes(&origin)?)?;
    Ok((
        TimelineId::from_bytes(&timeline)?,
        origin.map(|timeline| timeline.id),
    ))
}
