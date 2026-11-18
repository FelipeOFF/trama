//! O vínculo de cada thread com a sessão dela no agente externo (G07).

use std::path::PathBuf;

use rusqlite::{OptionalExtension, params};
use trama_core::external::{SessionBinding, SessionId};
use trama_core::{MutationVersion, ThreadId, TurnId};

use crate::threads::{claim_version, load_thread};
use crate::workspaces::path_text;
use crate::{Db, DbError};

impl Db {
    /// A sessão do agente externo guardada para a thread, se há uma.
    pub fn session_binding(&self, thread: ThreadId) -> Result<Option<SessionBinding>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let row: Option<(String, String, Option<Vec<u8>>)> = tx
                .query_row(
                    "SELECT session_id, cwd, cursor FROM acp_sessions WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .optional()?;
            row.map(|(session_id, cwd, cursor)| {
                Ok(SessionBinding {
                    session_id: SessionId::new(session_id),
                    cwd: PathBuf::from(cwd),
                    cursor: cursor
                        .map(|cursor| TurnId::from_bytes(&cursor))
                        .transpose()?,
                })
            })
            .transpose()
        })
    }

    /// Guarda a sessão da thread no lugar da que ela tinha. O cursor precisa ser um turno da
    /// thread.
    pub fn bind_session(
        &mut self,
        thread: ThreadId,
        binding: &SessionBinding,
        expected: MutationVersion,
    ) -> Result<SessionBinding, DbError> {
        let cwd = path_text(&binding.cwd)?;
        self.write(|tx, clock| {
            let now = clock.now();
            claim_version(tx, thread, expected, now)?;
            tx.execute(
                "INSERT INTO acp_sessions (thread_id, session_id, cwd, cursor, updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (thread_id) DO UPDATE SET session_id = excluded.session_id,
                     cwd = excluded.cwd, cursor = excluded.cursor,
                     updated_at = excluded.updated_at",
                params![
                    thread.as_bytes(),
                    binding.session_id.as_str(),
                    cwd,
                    binding.cursor.as_ref().map(TurnId::as_bytes),
                    now.as_millis(),
                ],
            )?;
            Ok(binding.clone())
        })
    }
}
