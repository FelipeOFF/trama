//! The links between threads brought from another app (#195, L128): a thread the other app
//! started as a subagent hangs below its parent as a native subagent, with no process behind it,
//! and the others hang below theirs as forks. Linking again changes nothing.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{Thread, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError};

/// How an imported thread hangs below its parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportedLink {
    /// A native subagent of the parent (#184), with the profile it keeps if it is continued.
    Subagent { profile: String },
    /// A plain fork of the parent (L32).
    Fork,
}

/// What linking did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkOutcome {
    /// The link is new.
    Linked,
    /// The thread already hung below the parent in the same way.
    Unchanged,
    /// The link does not enter, and why.
    Refused(LinkRefusal),
}

/// Why an imported thread cannot hang below its parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkRefusal {
    /// The thread already hangs below another thread, or below the parent in another way.
    OtherParent,
    /// The two threads are in different workspaces.
    OtherWorkspace,
    /// A subagent and its parent use different checkouts in the same workspace.
    OtherCheckout,
    /// The parent is the thread itself or hangs below it.
    Cycle,
}

impl Db {
    /// Hangs the imported thread `child` below `parent`, as a subagent or as a fork. The
    /// subagent works in the checkout it was imported into, which is the parent's, so it shares
    /// it (L103), and it has no turn, queue or lease: the card shows how its last turn ended.
    pub fn link_imported_thread(
        &mut self,
        child: ThreadId,
        parent: ThreadId,
        link: &ImportedLink,
    ) -> Result<LinkOutcome, DbError> {
        self.write(|tx, _| {
            if child == parent {
                return Ok(LinkOutcome::Refused(LinkRefusal::Cycle));
            }
            let thread = load_thread(tx, child)?;
            let mother = load_thread(tx, parent)?;
            if let Some(existing) = existing_link(tx, child)? {
                return Ok(if existing.0 == parent && existing.1 == link.kind() {
                    LinkOutcome::Unchanged
                } else {
                    LinkOutcome::Refused(LinkRefusal::OtherParent)
                });
            }
            if let Some(refusal) = checkout_refusal(&thread, &mother, link) {
                return Ok(LinkOutcome::Refused(refusal));
            }
            if hangs_below(tx, parent, child)? {
                return Ok(LinkOutcome::Refused(LinkRefusal::Cycle));
            }
            let created_at = thread.created_at.as_millis();
            match link {
                ImportedLink::Subagent { profile } => tx.execute(
                    "INSERT INTO thread_children
                         (thread_id, parent_thread_id, profile, shared_checkout, created_at)
                     VALUES (?1, ?2, ?3, 1, ?4)",
                    params![child.as_bytes(), parent.as_bytes(), profile, created_at],
                )?,
                ImportedLink::Fork => tx.execute(
                    "INSERT INTO thread_forks (thread_id, parent_thread_id, kind, created_at)
                     VALUES (?1, ?2, 'plain', ?3)",
                    params![child.as_bytes(), parent.as_bytes(), created_at],
                )?,
            };
            Ok(LinkOutcome::Linked)
        })
    }
}

impl ImportedLink {
    const fn kind(&self) -> &'static str {
        match self {
            Self::Subagent { .. } => "native",
            Self::Fork => "plain",
        }
    }
}

fn checkout_refusal(child: &Thread, parent: &Thread, link: &ImportedLink) -> Option<LinkRefusal> {
    if child.workspace_id != parent.workspace_id {
        return Some(LinkRefusal::OtherWorkspace);
    }
    (matches!(link, ImportedLink::Subagent { .. }) && child.checkout_id != parent.checkout_id)
        .then_some(LinkRefusal::OtherCheckout)
}

/// The parent and the existing kind of link, including ACP children and non-plain forks.
fn existing_link(
    tx: &Transaction<'_>,
    child: ThreadId,
) -> Result<Option<(ThreadId, String)>, DbError> {
    let found: Option<(Vec<u8>, String)> = tx
        .query_row(
            "SELECT parent_thread_id, CASE WHEN profile IS NULL THEN 'acp' ELSE 'native' END
             FROM thread_children WHERE thread_id = ?1
             UNION ALL
             SELECT parent_thread_id, kind FROM thread_forks WHERE thread_id = ?1
             LIMIT 1",
            [child.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    Ok(found
        .map(|(parent, kind)| ThreadId::from_bytes(&parent).map(|parent| (parent, kind)))
        .transpose()?)
}

/// Whether `thread` hangs below `ancestor`, through children and forks at any depth.
fn hangs_below(
    tx: &Transaction<'_>,
    thread: ThreadId,
    ancestor: ThreadId,
) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "WITH RECURSIVE links(thread_id, parent_thread_id) AS (
             SELECT thread_id, parent_thread_id FROM thread_children
             UNION ALL
             SELECT thread_id, parent_thread_id FROM thread_forks
         ),
         up(id) AS (
             SELECT parent_thread_id FROM links WHERE thread_id = ?1
             UNION
             SELECT links.parent_thread_id FROM links JOIN up ON links.thread_id = up.id
         )
         SELECT EXISTS (SELECT 1 FROM up WHERE id = ?2)",
        params![thread.as_bytes(), ancestor.as_bytes()],
        |row| row.get(0),
    )?)
}
