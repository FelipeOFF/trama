//! As threads filhas (H11): a thread de cada subagente do agente externo, ligada à thread mãe pela
//! sessão do subagente, e os turnos em que ele trabalha.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::external::SessionId;
use trama_core::{
    ChildLink, ModelRef, MutationVersion, Thread, ThreadId, Turn, TurnState, WorkspaceId,
};

use crate::threads::{claim_version, load_thread};
use crate::turns::{advance_in, open_turn_with};
use crate::{Db, DbError};

/// A filha da mãe para a sessão, se ela já existe.
fn find_child(
    tx: &Transaction<'_>,
    parent: ThreadId,
    session: &SessionId,
) -> Result<Option<ThreadId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT thread_id FROM thread_children
             WHERE parent_thread_id = ?1 AND session_id = ?2",
            params![parent.as_bytes(), session.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.map(|id| ThreadId::from_bytes(&id)).transpose()?)
}

impl Db {
    /// A thread filha do subagente `session` da thread mãe: a que já existe, ou uma nova, sem
    /// título, no workspace e no checkout da mãe e ligada a ela. Só a criação conta como mutação
    /// da mãe.
    pub fn child_thread(
        &mut self,
        parent: ThreadId,
        session: &SessionId,
        expected: MutationVersion,
    ) -> Result<Thread, DbError> {
        self.ensure_child_thread(parent, session, expected, None)
            .map(|(thread, _)| thread)
    }

    /// Returns the child and whether this transaction created it.
    pub fn ensure_child_thread(
        &mut self,
        parent: ThreadId,
        session: &SessionId,
        expected: MutationVersion,
        automatic: Option<bool>,
    ) -> Result<(Thread, bool), DbError> {
        self.write(|tx, clock| {
            if let Some(child) = find_child(tx, parent, session)? {
                return Ok((load_thread(tx, child)?, false));
            }
            let now = clock.now();
            let mother = load_thread(tx, parent)?;
            claim_version(tx, parent, expected, now)?;
            let id = ThreadId::new();
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, archived, mutation_version,
                 created_at, updated_at) VALUES (?1, ?2, ?3, 0, 0, ?4, ?4)",
                params![
                    id.as_bytes(),
                    mother.workspace_id.as_bytes(),
                    mother.checkout_id.as_bytes(),
                    now.as_millis()
                ],
            )?;
            tx.execute(
                "INSERT INTO thread_children (thread_id, parent_thread_id, session_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    id.as_bytes(),
                    parent.as_bytes(),
                    session.as_str(),
                    now.as_millis()
                ],
            )?;
            crate::compaction_modes::store_automatic_default(tx, id, automatic)?;
            Ok((load_thread(tx, id)?, true))
        })
    }

    /// As ligações das threads filhas do workspace, das filhas mais antigas para as mais novas.
    pub fn child_links(&self, workspace: WorkspaceId) -> Result<Vec<ChildLink>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT c.thread_id, c.parent_thread_id, c.session_id FROM thread_children c
                 JOIN threads t ON t.id = c.thread_id
                 WHERE t.workspace_id = ?1 ORDER BY t.created_at, t.id",
            )?;
            let rows = statement.query_map([workspace.as_bytes()], |row| {
                Ok((
                    row.get::<_, Vec<u8>>(0)?,
                    row.get::<_, Vec<u8>>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })?;
            rows.map(|row| {
                let (thread, parent, session) = row?;
                Ok(ChildLink {
                    thread_id: ThreadId::from_bytes(&thread)?,
                    parent_id: ThreadId::from_bytes(&parent)?,
                    session_id: SessionId::new(session),
                })
            })
            .collect()
        })
    }

    /// A thread's parent when the runtime created it for a subagent.
    pub fn subagent_parent(&self, thread: ThreadId) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT parent_thread_id FROM thread_children WHERE thread_id = ?1",
                [thread.as_bytes()],
                |row| row.get::<_, Vec<u8>>(0),
            )
            .optional()?
            .map(|parent| ThreadId::from_bytes(&parent))
            .transpose()
            .map_err(DbError::from)
        })
    }

    /// The child thread of the subagent `session` below `parent`, if it exists (#169).
    pub fn subagent_thread(
        &self,
        parent: ThreadId,
        session: &SessionId,
    ) -> Result<Option<ThreadId>, DbError> {
        self.read(|tx| find_child(tx, parent, session))
    }

    /// The parent of a subagent's thread and the subagent's session (#169).
    pub fn subagent_session(
        &self,
        thread: ThreadId,
    ) -> Result<Option<(ThreadId, SessionId)>, DbError> {
        self.read(|tx| {
            tx.query_row(
                "SELECT parent_thread_id, session_id FROM thread_children WHERE thread_id = ?1",
                [thread.as_bytes()],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?
            .map(|(parent, session)| Ok((ThreadId::from_bytes(&parent)?, SessionId::new(session))))
            .transpose()
        })
    }

    /// Abre na thread filha um turno sem mensagem da pessoa, já em `streaming`, para o trabalho do
    /// subagente. Como todo turno, ele não abre se a thread tem um turno aberto.
    pub fn start_child_turn(
        &mut self,
        thread: ThreadId,
        model: &ModelRef,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let (turn, _) = open_turn_with(tx, thread, model, &[], now)?;
            advance_in(tx, turn.id, &TurnState::Streaming, None, expected, now)
        })
    }
}
