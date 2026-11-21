//! Threads de um workspace.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, MutationVersion, Thread, ThreadId, Timestamp, WorkspaceId};

use crate::stored::{non_negative, saturated};
use crate::{Db, DbError};

const THREAD_COLUMNS: &str = "id, workspace_id, checkout_id, title, archived, mutation_version, \
                              created_at, updated_at, last_prompted_at";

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

impl Db {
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
        let title = clean_title(title);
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
                 mutation_version, created_at, updated_at)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5, ?5)",
                params![id.as_bytes(), workspace, checkout.as_bytes(), title, now],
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
}
