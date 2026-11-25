//! Threads de um workspace.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    CheckoutId, MutationVersion, Thread, ThreadId, ThreadStatus, Timestamp, Workspace, WorkspaceId,
};

use crate::batch;
use crate::stored::{non_negative, saturated};
use crate::turns::{TURN_COLUMNS, read_turn};
use crate::{Db, DbError};

const THREAD_COLUMNS: &str = "id, workspace_id, checkout_id, title, archived, mutation_version, \
                              created_at, updated_at, last_prompted_at";

type ListedThread = (Thread, Option<ThreadId>, ThreadStatus);

fn latest_statuses(tx: &Transaction<'_>) -> Result<HashMap<ThreadId, ThreadStatus>, DbError> {
    let mut statement = tx.prepare(&format!(
        "SELECT {TURN_COLUMNS} FROM turns WHERE id IN (
            SELECT (SELECT id FROM turns WHERE thread_id = threads.id
                    ORDER BY turn_index DESC LIMIT 1)
            FROM threads WHERE archived = 0
         )"
    ))?;
    let rows = statement.query_map([], read_turn)?;
    rows.map(|row| row?.thread_status()).collect()
}

fn listed_threads(tx: &Transaction<'_>) -> Result<Vec<ListedThread>, DbError> {
    let mut statuses = latest_statuses(tx)?;
    let mut statement = tx.prepare(&format!(
        "SELECT {THREAD_COLUMNS},
                (SELECT parent_thread_id FROM thread_children WHERE thread_id = threads.id)
         FROM threads WHERE archived = 0 ORDER BY created_at DESC, id DESC"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok((read_thread(row)?, row.get::<_, Option<Vec<u8>>>(9)?))
    })?;
    rows.map(|row| {
        let (raw, parent) = row?;
        let thread = raw.into_thread()?;
        let status = statuses.remove(&thread.id).unwrap_or(ThreadStatus::Idle);
        let parent = parent.as_deref().map(ThreadId::from_bytes).transpose()?;
        Ok((thread, parent, status))
    })
    .collect()
}

struct RawThread {
    id: Vec<u8>,
    workspace_id: Vec<u8>,
    checkout_id: Vec<u8>,
    title: Option<String>,
    archived: bool,
    mutation_version: i64,
    created_at: i64,
    updated_at: i64,
    last_prompted_at: Option<i64>,
}

impl RawThread {
    fn into_thread(self) -> Result<Thread, DbError> {
        Ok(Thread {
            id: ThreadId::from_bytes(&self.id)?,
            workspace_id: WorkspaceId::from_bytes(&self.workspace_id)?,
            checkout_id: CheckoutId::from_bytes(&self.checkout_id)?,
            title: self.title,
            archived: self.archived,
            mutation_version: MutationVersion::new(non_negative(
                "threads.mutation_version",
                self.mutation_version,
            )?),
            created_at: Timestamp::from_millis(self.created_at),
            updated_at: Timestamp::from_millis(self.updated_at),
            last_prompted_at: self.last_prompted_at.map(Timestamp::from_millis),
        })
    }
}

fn read_thread(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawThread> {
    Ok(RawThread {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        checkout_id: row.get(2)?,
        title: row.get(3)?,
        archived: row.get(4)?,
        mutation_version: row.get(5)?,
        created_at: row.get(6)?,
        updated_at: row.get(7)?,
        last_prompted_at: row.get(8)?,
    })
}

pub fn clean_title(title: Option<&str>) -> Option<String> {
    title
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned)
}

pub fn load_thread(conn: &rusqlite::Connection, id: ThreadId) -> Result<Thread, DbError> {
    conn.query_row(
        &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id = ?1"),
        [id.as_bytes()],
        read_thread,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "thread",
        id: id.to_string(),
    })?
    .into_thread()
}

/// Sobe a `mutation_version` da thread se ela ainda for a que a escrita declarou.
///
/// O `UPDATE … WHERE mutation_version = ?` decide e grava no mesmo statement, dentro da
/// transação `BEGIN IMMEDIATE` da mutação. Sem linha alterada, a escrita é recusada com
/// [`DbError::Conflict`] e a transação inteira volta atrás.
pub fn claim_version(
    tx: &Transaction<'_>,
    thread: ThreadId,
    expected: MutationVersion,
    now: Timestamp,
) -> Result<MutationVersion, DbError> {
    let changed = tx.execute(
        "UPDATE threads SET mutation_version = mutation_version + 1, updated_at = ?3
         WHERE id = ?1 AND mutation_version = ?2",
        params![
            thread.as_bytes(),
            saturated(expected.get()),
            now.as_millis()
        ],
    )?;
    if changed == 1 {
        return Ok(expected.next());
    }
    let actual = load_thread(tx, thread)?.mutation_version;
    Err(DbError::Conflict {
        thread: thread.to_string(),
        expected: expected.get(),
        actual: actual.get(),
    })
}

/// O que a thread apagada leva junto, na ordem em que as referências deixam apagar: cada statement
/// recebe a lista das threads apagadas em `{list}`.
const ERASED: [&str; 28] = [
    "DELETE FROM thread_state_blocks WHERE thread_id IN ({list})",
    "DELETE FROM isolated_checkouts WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_writes WHERE thread_id IN ({list})",
    "DELETE FROM thread_isolations WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_files WHERE thread_id IN ({list})",
    "DELETE FROM external_edit_roots WHERE thread_id IN ({list})",
    "DELETE FROM turn_checkout_threads WHERE thread_id IN ({list})",
    "DELETE FROM turn_environments WHERE thread_id IN ({list})",
    "DELETE FROM tool_environments WHERE thread_id IN ({list})",
    "DELETE FROM skill_hooks_spent WHERE invocation_id IN
     (SELECT id FROM skill_invocations WHERE thread_id IN ({list}))",
    "DELETE FROM skill_invocations WHERE thread_id IN ({list})",
    "DELETE FROM tool_output_pages WHERE handle IN
     (SELECT handle FROM tool_outputs WHERE thread_id IN ({list}))",
    "DELETE FROM tool_outputs WHERE thread_id IN ({list})",
    "DELETE FROM thread_compactions WHERE thread_id IN ({list})",
    "DELETE FROM request_usage WHERE thread_id IN ({list})",
    "DELETE FROM agent_turn_costs WHERE thread_id IN ({list})",
    "DELETE FROM agent_cost_baselines WHERE thread_id IN ({list})",
    "DELETE FROM send_now_requests WHERE turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM queue_successors WHERE ended_turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM queue_successors WHERE next_turn_id IN
     (SELECT id FROM turns WHERE thread_id IN ({list}))",
    "DELETE FROM acp_sessions WHERE thread_id IN ({list})",
    "DELETE FROM messages WHERE thread_id IN ({list})",
    "DELETE FROM queued_messages WHERE thread_id IN ({list})",
    "DELETE FROM thread_metadata WHERE thread_id IN ({list})",
    "DELETE FROM thread_settings WHERE thread_id IN ({list})",
    "DELETE FROM thread_children WHERE thread_id IN ({list})",
    "DELETE FROM turns WHERE thread_id IN ({list})",
    "DELETE FROM threads WHERE id IN ({list})",
];

/// A thread e as filhas dela, cada uma com as suas (H11), a pedida primeiro.
pub fn family(tx: &Transaction<'_>, id: ThreadId) -> Result<Vec<ThreadId>, DbError> {
    let mut statement = tx.prepare(
        "WITH RECURSIVE family (id) AS (
             SELECT ?1
             UNION ALL
             SELECT thread_children.thread_id FROM thread_children
             JOIN family ON thread_children.parent_thread_id = family.id
         )
         SELECT id FROM family",
    )?;
    let rows = statement.query_map([id.as_bytes()], |row| row.get::<_, Vec<u8>>(0))?;
    rows.map(|row| Ok(ThreadId::from_bytes(&row?)?)).collect()
}

impl Db {
    /// Reads the workspaces, visible threads, parents and statuses in one read snapshot.
    pub fn instance_threads(&self) -> Result<(Vec<Workspace>, Vec<ListedThread>), DbError> {
        self.read(|tx| Ok((crate::workspaces::list_workspaces(tx)?, listed_threads(tx)?)))
    }

    /// As threads dadas, pelo id, numa leitura só; um id que não existe fica de fora.
    pub fn threads_by_id(&self, ids: &[ThreadId]) -> Result<HashMap<ThreadId, Thread>, DbError> {
        let bytes: Vec<&[u8; 16]> = ids.iter().map(ThreadId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = bytes.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            batch::select(
                tx,
                &format!("SELECT {THREAD_COLUMNS} FROM threads WHERE id IN ({{list}})"),
                &[],
                &values,
                read_thread,
            )?
            .into_iter()
            .map(|raw| {
                let thread = raw.into_thread()?;
                Ok((thread.id, thread))
            })
            .collect()
        })
    }

    /// Cria uma thread no checkout dado, com título opcional.
    ///
    /// A thread pertence ao workspace do checkout. Um título vazio ou só com espaços vira
    /// thread sem título.
    pub fn create_thread(
        &mut self,
        checkout: CheckoutId,
        title: Option<&str>,
    ) -> Result<Thread, DbError> {
        self.create_thread_as(ThreadId::new(), checkout, title)
    }

    /// Como [`Db::create_thread`], com o id dado: quem manda o prompt de uma thread nova conhece o
    /// id dela antes de gravá-la, como os hooks que recebem o prompt com o `session_id`.
    pub fn create_thread_as(
        &mut self,
        id: ThreadId,
        checkout: CheckoutId,
        title: Option<&str>,
    ) -> Result<Thread, DbError> {
        self.create_thread_in(id, checkout, None, title)
    }

    /// Como [`Db::create_thread_as`], com o membro principal da thread na raiz de um workspace
    /// virtual (K34), que fica fixo.
    pub fn create_thread_in(
        &mut self,
        id: ThreadId,
        checkout: CheckoutId,
        primary: Option<CheckoutId>,
        title: Option<&str>,
    ) -> Result<Thread, DbError> {
        let title = clean_title(title);
        let primary = primary.map(|primary| primary.as_bytes().to_vec());
        let id = self.write(|tx, clock| {
            let workspace: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT workspace_id FROM checkouts WHERE id = ?1",
                    [checkout.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            let workspace = workspace.ok_or_else(|| DbError::NotFound {
                entity: "checkout",
                id: checkout.to_string(),
            })?;
            let now = clock.now().as_millis();
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, title, archived,
                 mutation_version, created_at, updated_at, primary_checkout_id)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5, ?5, ?6)",
                params![
                    id.as_bytes(),
                    workspace,
                    checkout.as_bytes(),
                    title,
                    now,
                    primary
                ],
            )?;
            Ok(id)
        })?;
        self.thread(id)
    }

    /// Uma thread pelo id.
    pub fn thread(&self, id: ThreadId) -> Result<Thread, DbError> {
        load_thread(&self.conn, id)
    }

    /// As threads de um workspace, da mais recente para a mais antiga.
    ///
    /// A lista padrão deixa as arquivadas de fora; `include_archived` as traz junto.
    pub fn list_threads(
        &self,
        workspace: WorkspaceId,
        include_archived: bool,
    ) -> Result<Vec<Thread>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {THREAD_COLUMNS} FROM threads
             WHERE workspace_id = ?1 AND (?2 OR archived = 0)
             ORDER BY created_at DESC, id DESC"
        ))?;
        let rows =
            statement.query_map(params![workspace.as_bytes(), include_archived], read_thread)?;
        rows.map(|row| row?.into_thread()).collect()
    }

    /// Troca o título da thread; `None` ou texto vazio tira o título.
    pub fn rename_thread(
        &mut self,
        id: ThreadId,
        title: Option<&str>,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        let title = clean_title(title);
        self.write(|tx, clock| {
            claim_version(tx, id, expected, clock.now())?;
            tx.execute(
                "UPDATE threads SET title = ?2 WHERE id = ?1",
                params![id.as_bytes(), title],
            )?;
            load_thread(tx, id)
        })
    }

    /// Arquiva ou desarquiva a thread.
    pub fn set_archived(
        &mut self,
        id: ThreadId,
        archived: bool,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.write(|tx, clock| {
            claim_version(tx, id, expected, clock.now())?;
            tx.execute(
                "UPDATE threads SET archived = ?2 WHERE id = ?1",
                params![id.as_bytes(), archived],
            )?;
            load_thread(tx, id)
        })
    }

    /// Apaga a thread e as filhas dela (H11) com tudo o que é delas: os turnos, as mensagens, a
    /// fila, os marcadores de compactação, as saídas guardadas, as skills invocadas, a sessão do
    /// agente, o resumo, os ambientes dos turnos e das tool calls e os registros de uso por
    /// request; a tabela diária fica. Uma thread com turno aberto, ou com uma filha com turno
    /// aberto, é recusada com [`DbError::ThreadRunning`], e nada é apagado. Devolve as threads
    /// apagadas, a pedida primeiro.
    pub fn delete_thread(&mut self, id: ThreadId) -> Result<Vec<ThreadId>, DbError> {
        self.write(|tx, _| {
            load_thread(tx, id)?;
            let threads = family(tx, id)?;
            let ids: Vec<&[u8; 16]> = threads.iter().map(ThreadId::as_bytes).collect();
            let values: Vec<&dyn ToSql> = ids.iter().map(|id| id as &dyn ToSql).collect();
            let running = batch::select(
                tx,
                "SELECT thread_id FROM turns WHERE thread_id IN ({list})
                 AND state IN ('pending', 'streaming', 'waiting')",
                &[],
                &values,
                |row| row.get::<_, Vec<u8>>(0),
            )?;
            if let Some(running) = running.first() {
                return Err(DbError::ThreadRunning {
                    thread: ThreadId::from_bytes(running)?.to_string(),
                });
            }
            for statement in ERASED {
                batch::execute(tx, statement, &[], &values)?;
            }
            crate::external_edits::collect(tx)?;
            Ok(threads)
        })
    }
}
