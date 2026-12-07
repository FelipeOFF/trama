//! What each thread's file pane shows (#201): the app's JSON of its splits and tabs, kept so it
//! comes back when the thread opens again, also after a restart.

use std::path::Path;

use rusqlite::{OptionalExtension, params};
use trama_core::{CheckoutId, ThreadId};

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

    /// Rewrites saved panes in one transaction, giving the app the IDs for the checkout root
    /// so it can update its versioned state, including panes the app has not opened.
    pub fn rewrite_file_pane_states(
        &mut self,
        root: &Path,
        mut rewrite: impl FnMut(&str, &[CheckoutId]) -> Option<String>,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            let mut checkouts = tx.prepare("SELECT id FROM checkouts WHERE root_path = ?1")?;
            let ids = checkouts
                .query_map([crate::workspaces::path_text(root)?], |row| {
                    row.get::<_, Vec<u8>>(0)
                })?
                .map(|id| Ok(CheckoutId::from_bytes(&id?)?))
                .collect::<Result<Vec<_>, DbError>>()?;
            let mut panes = tx.prepare("SELECT thread_id, state FROM file_pane_states")?;
            let states = panes
                .query_map([], |row| {
                    Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<Vec<_>, _>>()?;
            let mut update =
                tx.prepare("UPDATE file_pane_states SET state = ?1 WHERE thread_id = ?2")?;
            for (thread, state) in states {
                if let Some(state) = rewrite(&state, &ids) {
                    update.execute(params![state, thread])?;
                }
            }
            Ok(())
        })
    }
}
