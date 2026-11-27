//! What the person keeps on a thread from its context menu (#143, L32): pin, bookmark, the
//! thread marked unread by hand and the indicator of its last merge.

use rusqlite::{Transaction, params};
use trama_core::{MergeIndicator, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError};

/// The marks of the thread `{thread}`: pin, bookmark, merge result and both manual positions.
pub const MARKS: &str = "(SELECT pinned_at IS NOT NULL FROM thread_marks
                           WHERE thread_marks.thread_id = {thread}),
                          (SELECT bookmarked_at IS NOT NULL FROM thread_marks
                           WHERE thread_marks.thread_id = {thread}),
                          (SELECT merge_result FROM thread_marks
                           WHERE thread_marks.thread_id = {thread}),
                          (SELECT manual_position FROM thread_marks
                           WHERE thread_marks.thread_id = {thread}),
                          (SELECT pinned_position FROM thread_marks
                           WHERE thread_marks.thread_id = {thread})";

/// The marks of a thread, read from the columns of [`MARKS`] that start at `first`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Marks {
    pub pinned: bool,
    pub bookmarked: bool,
    pub merge: Option<MergeIndicator>,
    /// The place of the thread in the order the person dragged (#144), the smallest first.
    pub manual_position: Option<i64>,
    /// Position in Pinned, separate from the position the thread returns to when unpinned.
    pub pinned_position: Option<i64>,
}

impl Marks {
    pub fn read(row: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<Self> {
        Ok(Self {
            pinned: row.get::<_, Option<bool>>(first)?.unwrap_or(false),
            bookmarked: row.get::<_, Option<bool>>(first + 1)?.unwrap_or(false),
            merge: row
                .get::<_, Option<String>>(first + 2)?
                .as_deref()
                .and_then(MergeIndicator::parse),
            manual_position: row.get(first + 3)?,
            pinned_position: row.get(first + 4)?,
        })
    }
}

fn write_order(tx: &Transaction<'_>, column: &str, threads: &[ThreadId]) -> Result<(), DbError> {
    let mut positions = 0_i64..;
    // Keep each statement below SQLite's variable limit, including with a large archive.
    for batch in threads.chunks(400) {
        let values = vec!["(?, ?)"; batch.len()].join(", ");
        let rows: Vec<_> = batch.iter().zip(positions.by_ref()).collect();
        let bound = rows
            .iter()
            .flat_map(|(thread, position)| [thread.as_bytes() as &dyn rusqlite::ToSql, position]);
        tx.execute(
            &format!(
                "INSERT INTO thread_marks (thread_id, {column}) VALUES {values}
                 ON CONFLICT (thread_id) DO UPDATE SET {column} = excluded.{column}"
            ),
            rusqlite::params_from_iter(bound),
        )?;
    }
    Ok(())
}

impl Db {
    /// Pins the thread, or unpins it.
    pub fn set_thread_pinned(&mut self, thread: ThreadId, pinned: bool) -> Result<(), DbError> {
        self.set_mark(thread, "pinned_at", pinned)
    }

    /// Bookmarks the thread, or removes the bookmark.
    pub fn set_thread_bookmarked(
        &mut self,
        thread: ThreadId,
        bookmarked: bool,
    ) -> Result<(), DbError> {
        self.set_mark(thread, "bookmarked_at", bookmarked)
    }

    fn set_mark(&mut self, thread: ThreadId, column: &str, on: bool) -> Result<(), DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            let at = on.then(|| clock.now().as_millis());
            tx.execute(
                &format!(
                    "INSERT INTO thread_marks (thread_id, {column}) VALUES (?1, ?2)
                     ON CONFLICT (thread_id) DO UPDATE SET {column} = excluded.{column}"
                ),
                params![thread.as_bytes(), at],
            )?;
            Ok(())
        })
    }

    /// Keeps how the last merge of the thread ended, or clears the indicator with `None`.
    pub fn set_merge_indicator(
        &mut self,
        thread: ThreadId,
        merge: Option<MergeIndicator>,
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            load_thread(tx, thread)?;
            tx.execute(
                "INSERT INTO thread_marks (thread_id, merge_result) VALUES (?1, ?2)
                 ON CONFLICT (thread_id) DO UPDATE SET merge_result = excluded.merge_result",
                params![thread.as_bytes(), merge.map(MergeIndicator::as_str)],
            )?;
            Ok(())
        })
    }

    /// Saves both lists in one transaction. Each list is ordered with the first thread on top.
    pub fn set_thread_order(
        &mut self,
        threads: &[ThreadId],
        pinned: &[ThreadId],
    ) -> Result<(), DbError> {
        self.write(|tx, _| {
            write_order(tx, "manual_position", threads)?;
            write_order(tx, "pinned_position", pinned)
        })
    }

    /// Marks the thread as unread, until the person opens it again.
    pub fn mark_thread_unread(&mut self, thread: ThreadId) -> Result<(), DbError> {
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            tx.execute(
                "INSERT INTO thread_reads (thread_id, opened_at, seen_turn, marked_unread)
                 VALUES (?1, ?2, NULL, 1)
                 ON CONFLICT (thread_id) DO UPDATE SET marked_unread = 1",
                params![thread.as_bytes(), clock.now().as_millis()],
            )?;
            Ok(())
        })
    }
}
