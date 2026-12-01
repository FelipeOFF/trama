//! Os turnos abertos com a reserva viva (K04 do M5b) e as threads que dividem o checkout de um
//! turno (K05).
//!
//! Um turno conta como aberto em `pending`, `streaming` ou `waiting`, com a reserva viva: o prazo
//! dela ainda não passou, ou, num turno que ninguém reservou, os [`UNCLAIMED_LEASE`] desde que ele
//! abriu não passaram. É o mesmo prazo que o [`Db::close_expired_turn`] usa, então o turno de um
//! processo que morreu sai da conta quando a reserva vence, mesmo antes de alguém o encerrar. A
//! conta vale para todos os processos da instância, que dividem o banco.
//!
//! A família de uma thread é a raiz dela (a mãe mais antiga, subindo pelas threads filhas, H11) e
//! tudo o que desce da raiz. Cada turno vem com a raiz da família dele.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{CheckoutId, LOCAL_MACHINE, ThreadId, Timestamp, TurnId, TurnState, WorkspaceId};

use crate::leases::UNCLAIMED_LEASE;
use crate::stored::unknown;
use crate::turns::load_turn;
use crate::{Db, DbError};

/// Um turno aberto com a reserva viva.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LiveTurn {
    pub turn: TurnId,
    pub thread: ThreadId,
    /// A raiz da família da thread: ela mesma, ou a mãe mais antiga dela.
    pub family: ThreadId,
    /// O título da raiz da família, se ela tem um.
    pub family_title: Option<String>,
    /// `pending`, `streaming` ou `waiting`.
    pub state: TurnState,
    pub workspace: WorkspaceId,
    pub checkout: CheckoutId,
    /// A raiz canônica do checkout da thread.
    pub root: PathBuf,
    /// Os ambientes que o turno cita, sem o `@`, na ordem do prompt; vazio num turno sem registro.
    pub environments: Vec<String>,
}

/// Outra família de threads com turno aberto no mesmo checkout de um turno (K05), pela raiz.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CheckoutThread {
    /// A raiz da família.
    pub thread: ThreadId,
    /// O título da raiz, se ela tem um.
    pub title: Option<String>,
    /// Se a pasta de uma thread da família e a do turno são iguais ou uma está dentro da outra.
    pub same_folder: bool,
    /// Os ambientes remotos que um turno da família e o turno citam, sem o `@`, na ordem do
    /// prompt do turno.
    pub remotes: Vec<String>,
}

impl Db {
    /// Os turnos abertos com a reserva viva agora, em qualquer processo, sem os da família de
    /// `excluding`, dos que abriram primeiro aos mais novos.
    pub fn live_open_turns(&self, excluding: Option<ThreadId>) -> Result<Vec<LiveTurn>, DbError> {
        let now = self.now();
        self.read(|tx| live_in(tx, now, excluding))
    }

    /// Quantos dos [turnos abertos com a reserva viva](Db::live_open_turns) estão em `streaming`,
    /// em qualquer processo: os que gastam a máquina agora (K29 do grill do M5b).
    pub fn streaming_turns(&self) -> Result<u32, DbError> {
        let live = self.live_open_turns(None)?;
        let streaming = live
            .iter()
            .filter(|turn| turn.state == TurnState::Streaming)
            .count();
        Ok(u32::try_from(streaming).unwrap_or(u32::MAX))
    }

    /// As outras famílias de threads com turno aberto e reserva viva no mesmo checkout do turno
    /// (K04, K05): no mesmo workspace, com a pasta igual à do turno ou uma dentro da outra, ou com
    /// um ambiente remoto que os dois turnos citam. A família da thread do turno fica de fora, e
    /// cada família de fora vem uma vez, pela raiz, na ordem em que as raízes nasceram.
    pub fn checkout_threads(&self, turn: TurnId) -> Result<Vec<CheckoutThread>, DbError> {
        let now = self.now();
        self.read(|tx| {
            let thread = load_turn(tx, turn)?.thread_id;
            let (workspace, root, cited) = place_of(tx, thread, turn)?;
            let remotes: Vec<String> = cited
                .into_iter()
                .filter(|name| name != LOCAL_MACHINE)
                .collect();
            let mut found: Vec<CheckoutThread> = Vec::new();
            let mut positions: HashMap<ThreadId, usize> = HashMap::new();
            let folders = Folders::of(tx, workspace)?;
            let own = folders.of_thread(thread, &root);
            for live in live_in(tx, now, Some(thread))? {
                if live.workspace != workspace {
                    continue;
                }
                let theirs = folders.of_thread(live.thread, &live.root);
                let same_folder = own
                    .iter()
                    .any(|one| theirs.iter().any(|other| overlaps(one, other)));
                let shared: Vec<String> = remotes
                    .iter()
                    .filter(|name| live.environments.contains(name))
                    .cloned()
                    .collect();
                if !same_folder && shared.is_empty() {
                    continue;
                }
                let at = *positions.entry(live.family).or_insert_with(|| {
                    found.push(CheckoutThread {
                        thread: live.family,
                        title: live.family_title.clone(),
                        same_folder: false,
                        remotes: Vec::new(),
                    });
                    found.len() - 1
                });
                let entry = &mut found[at];
                entry.same_folder |= same_folder;
                for name in shared {
                    if !entry.remotes.contains(&name) {
                        entry.remotes.push(name);
                    }
                }
            }
            for entry in &mut found {
                entry
                    .remotes
                    .sort_by_key(|name| remotes.iter().position(|cited| cited == name));
            }
            Ok(found)
        })
    }
}

/// As pastas em que as threads de um workspace trabalham: a raiz do checkout ou, na raiz de um
/// workspace virtual, cada membro (K38), trocado pela peça viva da thread isolada.
struct Folders {
    /// A raiz do workspace, quando ele é virtual.
    virtual_root: Option<PathBuf>,
    /// Os membros, pelo apelido.
    members: Vec<(String, PathBuf)>,
    /// As peças vivas das threads isoladas do workspace, por thread e pelo rótulo.
    pieces: HashMap<ThreadId, HashMap<String, PathBuf>>,
}

impl Folders {
    fn of(tx: &Transaction<'_>, workspace: WorkspaceId) -> Result<Self, DbError> {
        let Some(members) = crate::members::virtual_members(tx, workspace)? else {
            return Ok(Self {
                virtual_root: None,
                members: Vec::new(),
                pieces: HashMap::new(),
            });
        };
        let virtual_root = crate::repositories::workspace_root(tx, workspace)?;
        let members = members
            .into_iter()
            .map(|member| (member.alias, member.root))
            .collect();
        let mut statement = tx.prepare(
            "SELECT ic.thread_id, ic.label, ic.root_path FROM isolated_checkouts ic
             JOIN threads th ON th.id = ic.thread_id
             WHERE th.workspace_id = ?1 AND ic.removed_at IS NULL AND ic.checkout_id IS NOT NULL",
        )?;
        let rows = statement.query_map([workspace.as_bytes()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        let mut pieces: HashMap<ThreadId, HashMap<String, PathBuf>> = HashMap::new();
        for row in rows {
            let (thread, label, root) = row?;
            pieces
                .entry(ThreadId::from_bytes(&thread)?)
                .or_default()
                .insert(label, PathBuf::from(root));
        }
        Ok(Self {
            virtual_root,
            members,
            pieces,
        })
    }

    /// As pastas da thread no checkout com a raiz em `root`: na raiz do workspace virtual, cada
    /// membro, ou a peça da thread com o apelido dele.
    fn of_thread(&self, thread: ThreadId, root: &Path) -> Vec<PathBuf> {
        if self.virtual_root.as_deref() != Some(root) {
            return vec![root.to_path_buf()];
        }
        let own = self.pieces.get(&thread);
        self.members
            .iter()
            .map(|(alias, member)| {
                own.and_then(|pieces| pieces.get(alias))
                    .unwrap_or(member)
                    .clone()
            })
            .collect()
    }
}

/// Se as duas pastas são iguais ou uma está dentro da outra, componente a componente (K05).
fn overlaps(one: &Path, other: &Path) -> bool {
    inside(one, other) || inside(other, one)
}

/// Se `path` é `dir` ou fica dentro dela, sem passar pela pasta oculta dos checkouts isolados ao
/// lado (K10): a cópia de outra thread ali não divide o checkout da raiz.
fn inside(path: &Path, dir: &Path) -> bool {
    path.strip_prefix(dir).is_ok_and(|rest| {
        rest.components()
            .next()
            .is_none_or(|first| first.as_os_str() != trama_core::ISOLATED_BESIDE_DIR)
    })
}

/// Se a thread, ou uma filha dela, tem um turno aberto com a reserva viva em `now` (K04): o
/// turno trabalha agora no checkout da thread.
pub fn family_working(
    tx: &Transaction<'_>,
    thread: ThreadId,
    now: Timestamp,
) -> Result<bool, DbError> {
    let threads = crate::threads::attached_family(tx, thread)?;
    any_working(tx, &threads, now)
}

pub fn any_working(
    tx: &Transaction<'_>,
    threads: &[ThreadId],
    now: Timestamp,
) -> Result<bool, DbError> {
    let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
    let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
    let unclaimed = i64::try_from(UNCLAIMED_LEASE.as_millis()).unwrap_or(i64::MAX);
    let now = now.as_millis();
    let working = crate::batch::select(
        tx,
        "SELECT 1 FROM turns WHERE state IN ('pending', 'streaming', 'waiting')
         AND ? <= COALESCE(lease_expires_at, started_at + ?) AND thread_id IN ({list})
         LIMIT 1",
        &[&now, &unclaimed],
        &values,
        |row| row.get::<_, i64>(0),
    )?;
    Ok(!working.is_empty())
}

impl Db {
    /// Se a thread, ou uma filha dela, tem um turno aberto com a reserva viva agora, em qualquer
    /// processo.
    pub fn thread_working(&self, thread: ThreadId) -> Result<bool, DbError> {
        let now = self.now();
        self.read(|tx| family_working(tx, thread, now))
    }
}

/// O workspace, a raiz do checkout e os ambientes citados do turno.
fn place_of(
    tx: &Transaction<'_>,
    thread: ThreadId,
    turn: TurnId,
) -> Result<(WorkspaceId, PathBuf, Vec<String>), DbError> {
    let (workspace, root, environments): (Vec<u8>, String, Option<String>) = tx.query_row(
        "SELECT th.workspace_id, c.root_path, e.environments FROM threads th
         JOIN checkouts c ON c.id = th.checkout_id
         LEFT JOIN turn_environments e ON e.turn_id = ?2
         WHERE th.id = ?1",
        params![thread.as_bytes(), turn.as_bytes()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    Ok((
        WorkspaceId::from_bytes(&workspace)?,
        PathBuf::from(root),
        cited(environments.as_deref())?,
    ))
}

fn cited(environments: Option<&str>) -> Result<Vec<String>, DbError> {
    environments.map_or_else(
        || Ok(Vec::new()),
        |text| serde_json::from_str(text).map_err(|_| unknown("turn_environments", text)),
    )
}

/// A raiz da família da thread: ela mesma, ou a mãe mais antiga, subindo pelas filhas.
fn family_root(tx: &Transaction<'_>, thread: ThreadId) -> Result<ThreadId, DbError> {
    let root: Option<Vec<u8>> = tx
        .query_row(
            "WITH RECURSIVE up (id, depth) AS (
                 SELECT ?1, 0
                 UNION ALL
                 SELECT c.parent_thread_id, up.depth + 1 FROM thread_children c
                 JOIN up ON c.thread_id = up.id
             )
             SELECT id FROM up ORDER BY depth DESC LIMIT 1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    root.map_or(Ok(thread), |id| Ok(ThreadId::from_bytes(&id)?))
}

/// Os turnos abertos com a reserva viva em `now`, sem os da família de `excluding`.
fn live_in(
    tx: &Transaction<'_>,
    now: Timestamp,
    excluding: Option<ThreadId>,
) -> Result<Vec<LiveTurn>, DbError> {
    let excluded = excluding
        .map(|thread| family_root(tx, thread))
        .transpose()?;
    let unclaimed = i64::try_from(UNCLAIMED_LEASE.as_millis()).unwrap_or(i64::MAX);
    let mut statement = tx.prepare(
        "WITH RECURSIVE
         open (turn_id, thread_id, state, resume_at, started_at) AS (
             SELECT id, thread_id, state, resume_at, started_at FROM turns
             WHERE state IN ('pending', 'streaming', 'waiting')
             AND ?1 <= COALESCE(lease_expires_at, started_at + ?2)
         ),
         up (thread_id, id, depth) AS (
             SELECT thread_id, thread_id, 0 FROM open
             UNION ALL
             SELECT up.thread_id, c.parent_thread_id, up.depth + 1 FROM thread_children c
             JOIN up ON c.thread_id = up.id
         ),
         roots (thread_id, root_id) AS (
             SELECT thread_id, id FROM up AS outer_up
             WHERE depth = (SELECT MAX(depth) FROM up WHERE up.thread_id = outer_up.thread_id)
         )
         SELECT o.turn_id, o.thread_id, r.root_id, root.title, o.state, o.resume_at,
                th.workspace_id, th.checkout_id, c.root_path, e.environments
         FROM open o
         JOIN roots r ON r.thread_id = o.thread_id
         JOIN threads th ON th.id = o.thread_id
         JOIN threads root ON root.id = r.root_id
         JOIN checkouts c ON c.id = th.checkout_id
         LEFT JOIN turn_environments e ON e.turn_id = o.turn_id
         ORDER BY root.created_at, root.rowid, o.started_at, o.turn_id",
    )?;
    let rows = statement.query_map(params![now.as_millis(), unclaimed], |row| {
        Ok(RawLive {
            turn: row.get(0)?,
            thread: row.get(1)?,
            family: row.get(2)?,
            family_title: row.get(3)?,
            state: row.get(4)?,
            resume_at: row.get(5)?,
            workspace: row.get(6)?,
            checkout: row.get(7)?,
            root: row.get(8)?,
            environments: row.get(9)?,
        })
    })?;
    let mut live = Vec::new();
    for row in rows {
        let turn = row?.into_live()?;
        if Some(turn.family) != excluded {
            live.push(turn);
        }
    }
    Ok(live)
}

struct RawLive {
    turn: Vec<u8>,
    thread: Vec<u8>,
    family: Vec<u8>,
    family_title: Option<String>,
    state: String,
    resume_at: Option<i64>,
    workspace: Vec<u8>,
    checkout: Vec<u8>,
    root: String,
    environments: Option<String>,
}

impl RawLive {
    fn into_live(self) -> Result<LiveTurn, DbError> {
        let state = match (self.state.as_str(), self.resume_at) {
            ("pending", _) => TurnState::Pending,
            ("streaming", _) => TurnState::Streaming,
            ("waiting", Some(resume_at)) => TurnState::Waiting {
                resume_at: Timestamp::from_millis(resume_at),
            },
            (other, _) => return Err(unknown("turns.state", other)),
        };
        Ok(LiveTurn {
            turn: TurnId::from_bytes(&self.turn)?,
            thread: ThreadId::from_bytes(&self.thread)?,
            family: ThreadId::from_bytes(&self.family)?,
            family_title: self.family_title,
            state,
            workspace: WorkspaceId::from_bytes(&self.workspace)?,
            checkout: CheckoutId::from_bytes(&self.checkout)?,
            root: PathBuf::from(self.root),
            environments: cited(self.environments.as_deref())?,
        })
    }
}
