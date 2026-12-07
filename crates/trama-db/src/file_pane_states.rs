//! What each thread's file pane shows (#201): the app's JSON of its splits and tabs, kept so it
//! comes back when the thread opens again, also after a restart.

use rusqlite::{OptionalExtension, params};
use trama_core::ThreadId;

use crate::threads::load_thread;
use crate::{Db, DbError};

impl Db {
    /// The state the thread's file pane kept; none when it kept none.
    pub fn file_pane_state(&self, thread: ThreadId) -> Result<Option<String>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            Ok(tx
                .query_row(
                    "SELECT state FROM file_pane_states WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    /// Keeps the state of the thread's file pane in place of the one it had; none drops it.
    pub fn set_file_pane_state(
        &mut self,
        thread: ThreadId,
        state: Option<&str>,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            match state {
                None => tx.execute(
                    "DELETE FROM file_pane_states WHERE thread_id = ?1",
                    [thread.as_bytes()],
                )?,
                Some(state) => tx.execute(
                    "INSERT INTO file_pane_states (thread_id, state) VALUES (?1, ?2)
                     ON CONFLICT (thread_id) DO UPDATE SET state = excluded.state",
                    params![thread.as_bytes(), state],
                )?,
            };
            Ok(())
        })
    }
}
