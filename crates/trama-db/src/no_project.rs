//! The thread without a project (#155, L42): a folder of its own inside the instance, with no
//! git, registered as the only checkout of a workspace that the lists of projects leave out.

use std::fs;
use std::path::Path;

use rusqlite::{OptionalExtension, params};
use trama_core::{CheckoutId, Thread, ThreadId, WorkspaceId};

use crate::marker::Kind;
use crate::workspaces::{self, Marking, NewCheckout, Seen};
use crate::{Db, DbError};

/// The name of the workspace behind a thread without a project; the person never sees it.
const WORKSPACE_NAME: &str = "No Project";

/// Whether the workspace `{workspace}` only holds a thread without a project.
pub const WITHOUT_PROJECT: &str =
    "EXISTS (SELECT 1 FROM no_project_workspaces WHERE workspace_id = {workspace})";

impl Db {
    /// Creates a thread without a project, with no title and no turn: its folder is
    /// `<managed>/<thread>`, created now, without git.
    pub fn create_thread_without_project(&mut self, managed: &Path) -> Result<Thread, DbError> {
        let thread = ThreadId::new();
        let root = managed.join(thread.to_string());
        let invalid = |root: &Path, error: std::io::Error| DbError::InvalidDirectory {
            path: root.to_path_buf(),
            reason: error.to_string(),
        };
        fs::create_dir_all(&root).map_err(|error| invalid(&root, error))?;
        let root = fs::canonicalize(&root).map_err(|error| invalid(&root, error))?;
        let seen = Seen::of(root)?;
        let workspace = WorkspaceId::new();
        let checkout = CheckoutId::new();
        self.write(|tx, clock| {
            let now = clock.now();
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
                seen: &seen,
                workspace,
                checkout,
                kind: Kind::Workspace,
            };
            workspaces::mark(tx, &[marking])?;
            Ok(())
        })?;
        self.create_thread_in(thread, checkout, None, None)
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
