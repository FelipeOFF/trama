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
        let pending: Vec<CommentGroup> = pending
            .iter()
            .map(|group| {
                let mut group = group.clone();
                group.before = self.redacted_text(&group.before);
                group.quote = self.redacted_text(&group.quote);
                group.after = self.redacted_text(&group.after);
                for comment in &mut group.comments {
                    comment.text = self.redacted_text(&comment.text);
                }
                group
            })
            .collect();
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            write_pending(tx, thread, &pending)
        })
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
    let json = serde_json::to_string(pending).unwrap_or_default();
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
