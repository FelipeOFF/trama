//! The empty thread of a project (#156): "New Thread in" creates it with no turn, in the project's
//! own checkout, and its first turn decides where it works, as a new thread's.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CheckoutId, Thread, ThreadId, WorkspaceId};

use crate::threads::insert_thread;
use crate::{Db, DbError};

impl Db {
    /// Creates an empty thread in the project, with no title and no turn, in its checkout at the
    /// root, or in its oldest checkout when none sits at the root; never in a thread's isolated
    /// copy. A workspace behind a thread without a project is not a project, and is not found.
    /// No prompt asked for a model yet, so the thread is born on the default model (L189).
    pub fn create_project_thread(
        &mut self,
        workspace: WorkspaceId,
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        self.write_new_thread(|tx, clock| {
            let checkout = project_checkout(tx, workspace)?;
            let thread = insert_thread(
                tx,
                ThreadId::new(),
                checkout,
                None,
                None,
                clock.now(),
                automatic,
            )?;
            crate::model_defaults::follow_default(tx, thread.id)?;
            let id = thread.id;
            Ok((thread, Some(id)))
        })
    }

    /// Whether the thread is an empty thread of a project that has not had a turn: no turn, no
    /// isolated checkout, live or removed, and neither a fork nor a child thread, which get their
    /// place when they are born. Its first turn picks the checkout as a new thread's.
    pub fn awaits_first_turn(&self, thread: ThreadId) -> Result<bool, DbError> {
        Ok(self.conn.query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM turns WHERE thread_id = t.id)
             AND NOT EXISTS (SELECT 1 FROM thread_isolations WHERE thread_id = t.id)
             AND NOT EXISTS (SELECT 1 FROM thread_forks WHERE thread_id = t.id)
             AND NOT EXISTS (SELECT 1 FROM thread_children WHERE thread_id = t.id)
             AND NOT EXISTS (SELECT 1 FROM no_project_workspaces
                             WHERE workspace_id = t.workspace_id)
             FROM threads t WHERE t.id = ?1",
            [thread.as_bytes()],
            |row| row.get::<_, bool>(0),
        )?)
    }
}

/// The checkout a new thread of the project works in.
fn project_checkout(tx: &Transaction<'_>, workspace: WorkspaceId) -> Result<CheckoutId, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT c.id FROM checkouts c
             WHERE c.workspace_id = ?1
             AND NOT EXISTS (SELECT 1 FROM no_project_workspaces WHERE workspace_id = ?1)
             AND NOT EXISTS (SELECT 1 FROM isolated_checkouts WHERE checkout_id = c.id)
             ORDER BY c.workspace_root DESC, c.created_at, c.id
             LIMIT 1",
            params![workspace.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    let found = found.ok_or_else(|| DbError::NotFound {
        entity: "workspace",
        id: workspace.to_string(),
    })?;
    Ok(CheckoutId::from_bytes(&found)?)
}
