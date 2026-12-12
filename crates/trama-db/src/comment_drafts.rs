//! The comments the person writes on excerpts of a thread and has not sent yet (#177, L87; #196):
//! the thread keeps all of them, as the reference's `Thread::pending_comments`, until they are
//! sent, cancelled or turned into notes, so they come back when the thread opens again.
//!
//! The row holds a JSON list of groups. The #177 kept one group, as a JSON object; a row in that
//! format reads as a list of that one group.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{CommentGroup, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError};

/// The version of the pending comments a submission takes from its source thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingDelivery {
    pub thread: ThreadId,
    pub groups: Vec<CommentGroup>,
}

impl PendingDelivery {
    pub(crate) fn consume(&self, tx: &Transaction<'_>) -> Result<(), DbError> {
        let mut pending = read_pending(tx, self.thread)?;
        if !self.groups.iter().all(|group| pending.contains(group)) {
            return Err(DbError::PendingCommentsChanged);
        }
        pending.retain(|group| !self.groups.contains(group));
        write_pending(tx, self.thread, &pending)
    }
}

impl Db {
    /// The thread's unsent comments, each the excerpt's group with the comment being written last
    /// in its chain; none when the thread has none, or the kept ones cannot be read any more.
    pub fn pending_comments(&self, thread: ThreadId) -> Result<Vec<CommentGroup>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            read_pending(tx, thread)
        })
    }

    /// Keeps the thread's unsent comments in place of the ones it had, with their texts
    /// redacted; an empty list drops them.
    pub fn set_pending_comments(
        &mut self,
        thread: ThreadId,
        pending: &[CommentGroup],
    ) -> Result<(), DbError> {
        let pending = self.redacted_groups(pending);
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            write_pending(tx, thread, &pending)
        })
    }

    /// Updates just the changed groups. A removal matches the saved version so that sending or
    /// cancelling an older draft cannot discard a newer edit from another view.
    pub fn update_pending_comments(
        &mut self,
        thread: ThreadId,
        removed: &[CommentGroup],
        updated: &[CommentGroup],
    ) -> Result<(), DbError> {
        let removed = self.redacted_groups(removed);
        let updated = self.redacted_groups(updated);
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            let mut pending = read_pending(tx, thread)?;
            pending.retain(|group| !removed.contains(group));
            for group in updated {
                if let Some(current) = pending
                    .iter_mut()
                    .find(|current| current.same_chain(&group))
                {
                    *current = group;
                } else {
                    pending.push(group);
                }
            }
            write_pending(tx, thread, &pending)
        })
    }

    pub(crate) fn redact_delivery(&self, delivery: &PendingDelivery) -> PendingDelivery {
        PendingDelivery {
            thread: delivery.thread,
            groups: self.redacted_groups(&delivery.groups),
        }
    }

    fn redacted_groups(&self, groups: &[CommentGroup]) -> Vec<CommentGroup> {
        groups
            .iter()
            .cloned()
            .map(|mut group| {
                group.before = self.redacted_text(&group.before);
                group.quote = self.redacted_text(&group.quote);
                group.after = self.redacted_text(&group.after);
                for comment in &mut group.comments {
                    comment.text = self.redacted_text(&comment.text);
                }
                for line in group.file.iter_mut().flat_map(|file| &mut file.lines) {
                    line.text = self.redacted_text(&line.text);
                }
                group
            })
            .collect()
    }
}

pub fn read_pending(tx: &Transaction<'_>, thread: ThreadId) -> Result<Vec<CommentGroup>, DbError> {
    let kept: Option<String> = tx
        .query_row(
            "SELECT draft FROM comment_drafts WHERE thread_id = ?1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(kept.map_or_else(Vec::new, |kept| decode(&kept)))
}

pub fn write_pending(
    tx: &Transaction<'_>,
    thread: ThreadId,
    pending: &[CommentGroup],
) -> Result<(), DbError> {
    if pending.is_empty() {
        tx.execute(
            "DELETE FROM comment_drafts WHERE thread_id = ?1",
            [thread.as_bytes()],
        )?;
        return Ok(());
    }
    let json = serde_json::to_string(pending)
        .map_err(|error| crate::stored::unknown("comment_drafts.draft", error))?;
    tx.execute(
        "INSERT INTO comment_drafts (thread_id, draft) VALUES (?1, ?2)
         ON CONFLICT (thread_id) DO UPDATE SET draft = excluded.draft",
        params![thread.as_bytes(), json],
    )?;
    Ok(())
}

/// The list the row holds, or the one group the #177 kept.
fn decode(kept: &str) -> Vec<CommentGroup> {
    serde_json::from_str::<Vec<CommentGroup>>(kept)
        .or_else(|_| serde_json::from_str::<CommentGroup>(kept).map(|group| vec![group]))
        .unwrap_or_default()
}
