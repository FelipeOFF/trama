//! The attachments of a thread (#150, L31): workspaces or checkouts the person added to the thread
//! ("Add Project to Thread"), each known by an alias. The thread works in them beside its own
//! checkout, which stays the primary one.

use std::path::PathBuf;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::{Availability, CheckoutId, RepositoryId, ThreadId};

use crate::members::{Member, members_of};
use crate::stored::parse;
use crate::threads::load_thread;
use crate::{Db, DbError};

/// The longest alias of an attachment.
const ALIAS_MAX: usize = 64;

/// Why the alias can't name an attachment, if it can't: it is the first part of the paths the
/// tools take, so it is a plain folder name.
pub fn alias_refusal(alias: &str) -> Option<&'static str> {
    if alias.is_empty() {
        return Some("it is empty");
    }
    if alias.chars().count() > ALIAS_MAX {
        return Some("it is longer than 64 characters");
    }
    if alias.starts_with('.') {
        return Some("it starts with a dot");
    }
    if !alias
        .chars()
        .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Some("it may only hold letters, digits, `-`, `_` and `.`");
    }
    None
}

/// The attachments of the thread, by when they were added.
pub fn attachments_of(conn: &Connection, thread: ThreadId) -> Result<Vec<Member>, DbError> {
    read_members(
        conn,
        thread,
        "SELECT thread_attachments.alias, checkouts.id, checkouts.root_path, checkouts.vcs,
                checkouts.repository_id
         FROM thread_attachments JOIN checkouts ON checkouts.id = thread_attachments.checkout_id
         WHERE thread_attachments.thread_id = ?1
         ORDER BY thread_attachments.created_at, thread_attachments.rowid",
    )
}

/// The real members of every virtual workspace attached through its root, by scoped alias.
pub fn attached_members(conn: &Connection, thread: ThreadId) -> Result<Vec<Member>, DbError> {
    read_members(
        conn,
        thread,
        "SELECT attachment.alias || '/' || member.member_alias, member.id, member.root_path,
                member.vcs, member.repository_id
         FROM thread_attachments attachment
         JOIN checkouts root ON root.id = attachment.checkout_id AND root.workspace_root = 1
         JOIN checkouts member ON member.workspace_id = root.workspace_id
                              AND member.member_alias IS NOT NULL
         WHERE attachment.thread_id = ?1
         ORDER BY attachment.created_at, attachment.rowid, member.member_alias",
    )
}

fn read_members(conn: &Connection, thread: ThreadId, sql: &str) -> Result<Vec<Member>, DbError> {
    let mut statement = conn.prepare(sql)?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, Option<Vec<u8>>>(4)?,
        ))
    })?;
    rows.map(|row| {
        let (alias, id, root, vcs, repository) = row?;
        let root = PathBuf::from(root);
        let availability = if root.is_dir() {
            Availability::Available
        } else {
            Availability::Unavailable
        };
        Ok(Member {
            alias,
            checkout: CheckoutId::from_bytes(&id)?,
            root,
            vcs: parse("checkouts.vcs", &vcs)?,
            repository: repository
                .map(|bytes| RepositoryId::from_bytes(&bytes))
                .transpose()?,
            availability,
        })
    })
    .collect()
}

/// Gives the fork the attachments of its origin (L31): the fork works in the same projects.
pub fn copy(tx: &Transaction<'_>, origin: ThreadId, fork: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO thread_attachments (thread_id, alias, checkout_id, created_at)
         SELECT ?2, alias, checkout_id, created_at FROM thread_attachments WHERE thread_id = ?1",
        params![origin.as_bytes(), fork.as_bytes()],
    )?;
    Ok(())
}

/// Refuses an alias or a checkout the thread already has: its own checkout, a member of its
/// virtual workspace or another attachment.
fn check_free(
    tx: &Transaction<'_>,
    thread: ThreadId,
    alias: &str,
    checkout: CheckoutId,
) -> Result<(), DbError> {
    if let Some(reason) = alias_refusal(alias) {
        return Err(DbError::AttachmentAlias {
            alias: alias.to_owned(),
            reason: reason.to_owned(),
        });
    }
    let record = load_thread(tx, thread)?;
    // Only a thread at the root of a virtual workspace works in its members.
    let at_root: bool = tx.query_row(
        "SELECT workspace_root FROM checkouts WHERE id = ?1",
        [record.checkout_id.as_bytes()],
        |row| row.get(0),
    )?;
    let members = if at_root {
        members_of(tx, record.workspace_id)?
    } else {
        Vec::new()
    };
    let attached = attachments_of(tx, thread)?;
    let own = record.checkout_id == checkout
        || members.iter().any(|member| member.checkout == checkout)
        || attached.iter().any(|member| member.checkout == checkout);
    if own {
        return Err(DbError::AlreadyAttached {
            thread: thread.to_string(),
        });
    }
    let taken = members
        .iter()
        .chain(&attached)
        .any(|member| member.alias == alias);
    if taken {
        return Err(DbError::AttachmentAlias {
            alias: alias.to_owned(),
            reason: "another project of the thread has it".to_owned(),
        });
    }
    Ok(())
}

impl Db {
    /// Attaches the checkout to the thread under the alias, and returns the thread's attachments.
    /// An alias that is not a plain folder name or that the thread already uses is refused with
    /// [`DbError::AttachmentAlias`], and a checkout the thread already works in with
    /// [`DbError::AlreadyAttached`].
    pub fn attach_to_thread(
        &mut self,
        thread: ThreadId,
        alias: &str,
        checkout: CheckoutId,
    ) -> Result<Vec<Member>, DbError> {
        self.write(|tx, clock| {
            let found: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM checkouts WHERE id = ?1",
                    [checkout.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            if found.is_none() {
                return Err(DbError::NotFound {
                    entity: "checkout",
                    id: checkout.to_string(),
                });
            }
            check_free(tx, thread, alias, checkout)?;
            tx.execute(
                "INSERT INTO thread_attachments (thread_id, alias, checkout_id, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    thread.as_bytes(),
                    alias,
                    checkout.as_bytes(),
                    clock.now().as_millis()
                ],
            )?;
            attachments_of(tx, thread)
        })
    }

    /// Takes the attachment out of the thread; `false` when the thread had none under the alias.
    pub fn detach_from_thread(&mut self, thread: ThreadId, alias: &str) -> Result<bool, DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            let removed = tx.execute(
                "DELETE FROM thread_attachments WHERE thread_id = ?1 AND alias = ?2",
                params![thread.as_bytes(), alias],
            )?;
            Ok(removed > 0)
        })
    }

    /// The attachments of the thread, by when they were added.
    pub fn thread_attachments(&self, thread: ThreadId) -> Result<Vec<Member>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            attachments_of(tx, thread)
        })
    }
}
