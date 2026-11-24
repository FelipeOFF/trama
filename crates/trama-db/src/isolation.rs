//! O checkout isolado de uma thread (#129, K09 a K19 e K38, ADR 0008): a cópia que o Trama cria
//! para uma thread só, a partir do checkout de origem, e as peças dela.
//!
//! O banco guarda o vínculo da thread com o checkout de origem, as peças da cópia e o que o agente
//! já recebeu. Quem cria a cópia no disco, roda o git e decide os avisos é o runtime; o banco
//! monta, mescla e desmonta as peças que são linhas do tempo.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, FileId, ThreadId, TimelineId, Timestamp};
use trama_sync::{Content, Heads};

use crate::stored::unknown;
use crate::threads::load_thread;
use crate::{Db, DbError, Merged, trees};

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
    let kind: String = row.get(4)?;
    Ok(IsolatedPiece {
        label: row.get(0)?,
        origin: CheckoutId::from_bytes(&row.get::<_, Vec<u8>>(1)?)?,
        checkout: row
            .get::<_, Option<Vec<u8>>>(2)?
            .map(|bytes| CheckoutId::from_bytes(&bytes))
            .transpose()?,
        root: PathBuf::from(row.get::<_, String>(3)?),
        kind: IsolationKind::parse(&kind)?,
        branch: row.get(5)?,
        timeline: row
            .get::<_, Option<Vec<u8>>>(6)?
            .map(|bytes| TimelineId::from_bytes(&bytes))
            .transpose()?,
        created_at: Timestamp::from_millis(row.get(7)?),
        removed_at: row.get::<_, Option<i64>>(8)?.map(Timestamp::from_millis),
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

/// Desmonta o checkout de uma peça e o apaga quando nada mais o usa: a árvore que nasceu nele,
/// como a de um worktree que um turno de agente externo sincronizou, o segura.
fn drop_checkout(tx: &Transaction<'_>, checkout: CheckoutId) -> Result<(), DbError> {
    let id = checkout.as_bytes();
    tx.execute(
        "DELETE FROM mount_files_behind WHERE checkout_id = ?1",
        [id],
    )?;
    tx.execute("DELETE FROM mount_files WHERE checkout_id = ?1", [id])?;
    tx.execute("DELETE FROM mounts WHERE checkout_id = ?1", [id])?;
    tx.execute(
        "DELETE FROM checkouts WHERE id = ?1
         AND NOT EXISTS (SELECT 1 FROM trees WHERE checkout_id = ?1)
         AND NOT EXISTS (SELECT 1 FROM threads WHERE checkout_id = ?1)",
        [id],
    )?;
    Ok(())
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
        let root = crate::workspaces::path_text(root)?.to_owned();
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let now = clock.now().as_millis();
            if let Some(checkout) = works_in {
                tx.execute(
                    "UPDATE threads SET checkout_id = ?2 WHERE id = ?1",
                    params![thread.as_bytes(), checkout.as_bytes()],
                )?;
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
            for piece in new {
                let mark = piece
                    .timeline
                    .map(|timeline| trees::heads(tx, timeline).map(|heads| heads.to_bytes()))
                    .transpose()?;
                let path = crate::workspaces::path_text(&piece.root)?;
                tx.execute(
                    "INSERT OR REPLACE INTO isolated_checkouts
                         (thread_id, origin_checkout_id, checkout_id, label, root_path, kind,
                          branch, timeline_id, fork_mark, origin_mark, created_at, removed_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10, NULL)",
                    params![
                        thread.as_bytes(),
                        piece.origin.as_bytes(),
                        piece.checkout.as_bytes(),
                        piece.label,
                        path,
                        piece.kind.as_str(),
                        piece.branch,
                        piece.timeline.map(|timeline| timeline.as_bytes().to_vec()),
                        mark,
                        now
                    ],
                )?;
            }
            isolation_of(tx, thread)?.ok_or_else(|| DbError::NotFound {
                entity: "checkout isolado",
                id: thread.to_string(),
            })
        })
    }

    /// O checkout registrado com a raiz `root`, de qualquer workspace.
    pub fn checkout_at(&self, root: &Path) -> Result<Option<CheckoutId>, DbError> {
        let root = crate::workspaces::path_text(root)?.to_owned();
        self.read(|tx| {
            tx.query_row(
                "SELECT id FROM checkouts WHERE root_path = ?1 ORDER BY created_at LIMIT 1",
                [root],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|id| Ok(CheckoutId::from_bytes(&id)?))
            .transpose()
        })
    }

    /// A raiz do checkout registrado, de qualquer workspace, mais próximo que contém `dir` ou é
    /// ele, pelo caminho canônico.
    pub fn enclosing_checkout(&self, dir: &Path) -> Result<Option<PathBuf>, DbError> {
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
                .max_by_key(|root| root.components().count()))
        })
    }

    /// Desmonta e apaga os checkouts de uma cópia que não chegou a ser gravada, os de dentro
    /// primeiro.
    pub fn drop_checkouts(&mut self, checkouts: &[CheckoutId]) -> Result<(), DbError> {
        self.write(|tx, _| {
            for checkout in checkouts.iter().rev() {
                drop_checkout(tx, *checkout)?;
            }
            Ok(())
        })
    }

    /// O checkout isolado da thread, vivo ou recolhido, se ela já teve um.
    pub fn isolation(&self, thread: ThreadId) -> Result<Option<Isolation>, DbError> {
        self.read(|tx| isolation_of(tx, thread))
    }

    /// Os checkouts isolados vivos de todas as threads da instância, do mais antigo para o mais
    /// novo.
    pub fn live_isolations(&self) -> Result<Vec<Isolation>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT thread_id FROM thread_isolations WHERE removed_at IS NULL
                 ORDER BY created_at, thread_id",
            )?;
            let ids = statement
                .query_map([], |row| row.get::<_, Vec<u8>>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            let mut found = Vec::new();
            for id in ids {
                if let Some(isolation) = isolation_of(tx, ThreadId::from_bytes(&id)?)? {
                    found.push(isolation);
                }
            }
            Ok(found)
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
    /// A conferência e o recolhimento vão na mesma transação: uma thread, ou uma filha dela, com
    /// um turno aberto de reserva viva trabalha agora na cópia, e nada muda. Devolve se recolheu.
    pub fn drop_isolation(&mut self, thread: ThreadId) -> Result<bool, DbError> {
        let now = self.now();
        self.write(|tx, clock| {
            if crate::open_turns::family_working(tx, thread, now)? {
                return Ok(false);
            }
            let Some(isolation) = isolation_of(tx, thread)? else {
                return Ok(true);
            };
            let now = clock.now().as_millis();
            let current = load_thread(tx, thread)?.checkout_id;
            let pieces_checkouts: Vec<CheckoutId> = isolation
                .pieces
                .iter()
                .filter_map(|piece| piece.checkout)
                .collect();
            if pieces_checkouts.contains(&current) {
                tx.execute(
                    "UPDATE threads SET checkout_id = ?2 WHERE id = ?1",
                    params![thread.as_bytes(), isolation.origin.as_bytes()],
                )?;
            }
            // Os worktrees de dentro antes da raiz, que os contém.
            for checkout in pieces_checkouts.iter().rev() {
                drop_checkout(tx, *checkout)?;
            }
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

    /// Se a linha do tempo da peça tem edições que a origem ainda não tem.
    pub fn timeline_unmerged(&self, thread: ThreadId, label: &str) -> Result<bool, DbError> {
        self.read(|tx| {
            let (fork, origin) = timelines_of(tx, thread, label)?;
            let Some(origin) = origin else {
                return Ok(false);
            };
            let found = trees::timeline(tx, fork)?;
            let document = trees::load(tx, found.tree_id, trees::actor(tx)?)?;
            let origin_heads = trees::heads(tx, origin)?;
            let union = document.union(&origin_heads, &trees::heads(tx, fork)?)?;
            Ok(!document.same_state(&union, &origin_heads)?)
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
        let piece = self
            .read(|tx| pieces(tx, thread))?
            .into_iter()
            .find(|piece| piece.label == label)
            .ok_or_else(|| DbError::NotFound {
                entity: "peça do checkout isolado",
                id: label.to_owned(),
            })?;
        for checkout in piece.checkout.into_iter().chain([piece.origin]) {
            // Um checkout indisponível fica de fora, e o merge avisa.
            let _ = self.sync_only(checkout);
        }
        // A leitura das marcas, o merge e a gravação das marcas novas vão numa transação só: uma
        // edição que chega no meio não passa a contar como mesclada.
        self.write(|tx, clock| {
            let (fork, origin) = timelines_of(tx, thread, label)?;
            let origin = origin.ok_or_else(|| DbError::NotFound {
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
            Ok(TimelineMerge { merged, both })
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
