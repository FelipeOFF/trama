//! The thread without a project (#155, L42): a folder of its own inside the instance, with no
//! git, registered as the only checkout of a workspace that the lists of projects leave out.

use std::fs;
use std::path::Path;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{CheckoutId, Thread, ThreadId, Timestamp, WorkspaceId};

use crate::marker::Kind;
use crate::threads::insert_thread;
use crate::workspaces::{self, Marking, NewCheckout, Seen};
use crate::{Db, DbError, batch};

/// The name of the workspace behind a thread without a project; the person never sees it.
const WORKSPACE_NAME: &str = "No Project";

/// Whether the workspace `{workspace}` only holds a thread without a project.
pub const WITHOUT_PROJECT: &str =
    "EXISTS (SELECT 1 FROM no_project_workspaces WHERE workspace_id = {workspace})";

impl Db {
    /// Creates a thread without a project, with no title and no turn: its folder is
    /// `<managed>/<thread>`, created now, without git. No prompt asked for a model yet, so the
    /// thread is born on the default model (L189).
    pub fn create_thread_without_project(&mut self, managed: &Path) -> Result<Thread, DbError> {
        self.create_thread_without_project_with_default(managed, None)
    }

    /// Creates the thread and copies its automatic compaction setting in the same transaction.
    pub fn create_thread_without_project_with_default(
        &mut self,
        managed: &Path,
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        let thread = ThreadId::new();
        let root = managed.join(thread.to_string());
        fs::create_dir_all(managed).map_err(|error| invalid_directory(managed, error))?;
        fs::create_dir(&root).map_err(|error| invalid_directory(&root, error))?;
        let created = self.register_thread_without_project(thread, &root, automatic);
        if created.is_err() {
            // Only clean up a directory created by this call, before any thread can use it.
            let _ = fs::remove_dir_all(&root);
        }
        created
    }

    fn register_thread_without_project(
        &mut self,
        thread: ThreadId,
        root: &Path,
        automatic: Option<bool>,
    ) -> Result<Thread, DbError> {
        let seen = seen(root)?;
        self.write_new_thread(|tx, clock| {
            let now = clock.now();
            let checkout = insert_place(tx, &seen, now)?;
            let created = insert_thread(tx, thread, checkout, None, None, now, automatic)?;
            crate::model_defaults::follow_default(tx, thread)?;
            Ok((created, Some(thread)))
        })
    }

    /// Whether the workspace only holds a thread without a project.
    pub fn is_without_project(&self, workspace: WorkspaceId) -> Result<bool, DbError> {
        let found = self
            .conn
            .query_row(
                "SELECT 1 FROM no_project_workspaces WHERE workspace_id = ?1",
                [workspace.as_bytes()],
                |_| Ok(()),
            )
            .optional()?;
        Ok(found.is_some())
    }
}

/// The folder, by its canonical path, ready to be registered.
pub fn seen(root: &Path) -> Result<Seen, DbError> {
    Seen::of(fs::canonicalize(root).map_err(|error| invalid_directory(root, error))?)
}

/// Registers the folder as the only checkout of a new workspace behind a thread without a
/// project, with its marker, and returns the checkout.
pub fn insert_place(
    tx: &Transaction<'_>,
    seen: &Seen,
    now: Timestamp,
) -> Result<CheckoutId, DbError> {
    let workspace = WorkspaceId::new();
    let checkout = CheckoutId::new();
    tx.execute(
        "INSERT INTO workspaces (id, name, created_at, last_opened_at, kind)
         VALUES (?1, ?2, ?3, ?3, 'directory')",
        params![workspace.as_bytes(), WORKSPACE_NAME, now.as_millis()],
    )?;
    tx.execute(
        "INSERT INTO no_project_workspaces (workspace_id) VALUES (?1)",
        [workspace.as_bytes()],
    )?;
    let new = NewCheckout {
        id: checkout,
        workspace,
        root: &seen.root_text,
        common: None,
        workspace_root: true,
    };
    workspaces::insert_checkouts(tx, std::slice::from_ref(&new), now)?;
    let marking = Marking {
        seen,
        workspace,
        checkout,
        kind: Kind::Workspace,
    };
    workspaces::mark(tx, &[marking])?;
    Ok(checkout)
}

/// What a hidden workspace keeps beside its threads, erased in this order once its last thread is
/// gone (L45): `{list}` contains their workspace IDs.
const LEFT_BEHIND: [&str; 12] = [
    "DELETE FROM mount_files_behind WHERE checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM mount_files WHERE checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM mounts WHERE checkout_id IN (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM tree_changes WHERE tree_id IN (SELECT id FROM trees WHERE checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list})))",
    "DELETE FROM blobs WHERE tree_id IN (SELECT id FROM trees WHERE checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list})))",
    "DELETE FROM timelines WHERE tree_id IN (SELECT id FROM trees WHERE checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list})))",
    "DELETE FROM trees WHERE checkout_id IN (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM isolated_checkouts WHERE origin_checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM thread_isolations WHERE origin_checkout_id IN
     (SELECT id FROM checkouts WHERE workspace_id IN ({list}))",
    "DELETE FROM checkouts WHERE workspace_id IN ({list})",
    "DELETE FROM repositories WHERE workspace_id IN ({list})",
    "DELETE FROM workspaces WHERE id IN ({list})",
];

/// Erases the hidden workspaces of threads without a project that have no thread left (L45),
/// with their checkout and what the database kept of its folder. The caller removes the folders.
pub fn erase_left_behind(tx: &Transaction<'_>, workspaces: &[Vec<u8>]) -> Result<(), DbError> {
    let values: Vec<&dyn ToSql> = workspaces
        .iter()
        .map(|workspace| workspace as &dyn ToSql)
        .collect();
    let empty: Vec<Vec<u8>> = batch::select(
        tx,
        "SELECT id FROM workspaces WHERE id IN ({list})
         AND NOT EXISTS (SELECT 1 FROM threads WHERE workspace_id = workspaces.id)",
        &[],
        &values,
        |row| row.get(0),
    )?;
    let values: Vec<&dyn ToSql> = empty
        .iter()
        .map(|workspace| workspace as &dyn ToSql)
        .collect();
    for statement in LEFT_BEHIND {
        batch::execute(tx, statement, &[], &values)?;
    }
    Ok(())
}

fn invalid_directory(path: &Path, error: std::io::Error) -> DbError {
    DbError::InvalidDirectory {
        path: path.to_path_buf(),
        reason: error.to_string(),
    }
}
