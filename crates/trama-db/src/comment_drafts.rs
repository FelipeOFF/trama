//! The comment the person writes on an excerpt of a thread and has not sent yet (#177, L87): one
//! per thread, kept until it is sent, cancelled or turned into a note, so it comes back when the
//! thread opens again.

use rusqlite::{OptionalExtension, params};
use trama_core::{CommentGroup, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError};

impl Db {
    /// The thread's unsent comment: the excerpt's group, the comment being written last in its
    /// chain; `None` when there is none, or the kept one cannot be read any more.
    pub fn comment_draft(&self, thread: ThreadId) -> Result<Option<CommentGroup>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let draft: Option<String> = tx
                .query_row(
                    "SELECT draft FROM comment_drafts WHERE thread_id = ?1",
                    [thread.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            Ok(draft.and_then(|draft| serde_json::from_str(&draft).ok()))
        })
    }

    /// Keeps the thread's unsent comment in place of the one it had, with its texts redacted;
    /// `None` drops it.
    pub fn set_comment_draft(
        &mut self,
        thread: ThreadId,
        draft: Option<&CommentGroup>,
    ) -> Result<(), DbError> {
        let draft = draft.map(|group| {
            let mut group = group.clone();
            group.before = self.redacted_text(&group.before);
            group.quote = self.redacted_text(&group.quote);
            group.after = self.redacted_text(&group.after);
            for comment in &mut group.comments {
                comment.text = self.redacted_text(&comment.text);
            }
            serde_json::to_string(&group).unwrap_or_default()
        });
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            match &draft {
                Some(draft) => tx.execute(
                    "INSERT INTO comment_drafts (thread_id, draft) VALUES (?1, ?2)
                     ON CONFLICT (thread_id) DO UPDATE SET draft = excluded.draft",
                    params![thread.as_bytes(), draft],
                )?,
                None => tx.execute(
                    "DELETE FROM comment_drafts WHERE thread_id = ?1",
                    [thread.as_bytes()],
                )?,
            };
            Ok(())
        })
    }
}
