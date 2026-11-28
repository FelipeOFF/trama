//! What the person keeps on a thread from its context menu (#143, L32): pin, bookmark, the
//! thread marked unread by hand and the indicator of its last merge.

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::{Transaction, params};
use trama_core::{MergeIndicator, ThreadId};

use crate::threads::load_thread;
use crate::{Db, DbError, batch};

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

/// The positions assigned by a sidebar drag.
#[derive(Debug)]
pub struct ThreadOrder {
    pub ordinary: HashMap<ThreadId, i64>,
    pub pinned: HashMap<ThreadId, i64>,
}

/// Reuse the moved threads' positions and leave the positions of other threads reserved.
fn order_positions(
    tx: &Transaction<'_>,
    column: &str,
    threads: &[ThreadId],
) -> Result<BTreeSet<i64>, DbError> {
    let moved: HashSet<&[u8]> = threads
        .iter()
        .map(|thread| thread.as_bytes().as_slice())
        .collect();
    let mut statement = tx.prepare(&format!(
        "SELECT thread_id, {column} FROM thread_marks WHERE {column} IS NOT NULL"
    ))?;
    let rows = statement.query_map([], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?))
    })?;
    let mut used = HashMap::new();
    for row in rows {
        let (thread, position) = row?;
        let available = moved.contains(thread.as_slice());
        used.entry(position)
            .and_modify(|shared| *shared &= available)
            .or_insert(available);
    }
    let mut positions: BTreeSet<_> = used
        .iter()
        .filter_map(|(&position, &available)| available.then_some(position))
        .collect();
    let needed = threads.len().saturating_sub(positions.len());
    positions.extend(
        (0..)
            .filter(|position| !used.contains_key(position))
            .take(needed),
    );
    Ok(positions)
}

fn write_order(
    tx: &Transaction<'_>,
    column: &str,
    threads: &[ThreadId],
) -> Result<HashMap<ThreadId, i64>, DbError> {
    if threads.is_empty() {
        return Ok(HashMap::new());
    }
    let mut positions = order_positions(tx, column, threads)?.into_iter();
    let mut written = HashMap::with_capacity(threads.len());
    // Keep each statement below SQLite's variable limit, including with a large archive.
    for batch in threads.chunks(400) {
        let values = vec!["(?, ?)"; batch.len()].join(", ");
        let rows: Vec<_> = batch.iter().zip(positions.by_ref()).collect();
        let bound = rows
            .iter()
            .flat_map(|(thread, position)| [thread.as_bytes() as &dyn rusqlite::ToSql, position]);
        tx.execute(
            &format!(
                "WITH requested(thread_id, position) AS (VALUES {values})
                 INSERT INTO thread_marks (thread_id, {column})
                 SELECT requested.thread_id, requested.position
                 FROM requested JOIN threads ON threads.id = requested.thread_id
                 WHERE true
                 ON CONFLICT (thread_id) DO UPDATE SET {column} = excluded.{column}"
            ),
            rusqlite::params_from_iter(bound),
        )?;
        written.extend(
            rows.into_iter()
                .map(|(thread, position)| (*thread, position)),
        );
    }
    Ok(written)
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

    /// Saves the displayed order, with the first thread on top and other positions reserved.
    /// If either endpoint of the drag was deleted, returns `false` without changing the order.
    pub fn set_thread_order(
        &mut self,
        moved: [ThreadId; 2],
        threads: &[ThreadId],
        pinned: &[ThreadId],
    ) -> Result<Option<ThreadOrder>, DbError> {
        self.write(|tx, _| {
            let endpoints = tx.query_row(
                "SELECT count(*) FROM threads WHERE id IN (?1, ?2)",
                params![moved[0].as_bytes(), moved[1].as_bytes()],
                |row| row.get::<_, i64>(0),
            )?;
            if endpoints != 2 {
                return Ok(None);
            }
            Ok(Some(ThreadOrder {
                ordinary: write_order(tx, "manual_position", threads)?,
                pinned: write_order(tx, "pinned_position", pinned)?,
            }))
        })
    }

    /// Marks every thread as unread in one write ("Mark All as Unread"); an id that is not a
    /// thread refuses the whole list.
    pub fn mark_threads_unread(&mut self, threads: &[ThreadId]) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let values = all_threads(tx, threads)?;
            let at = clock.now().as_millis();
            batch::execute(
                tx,
                "INSERT INTO thread_reads (thread_id, opened_at, seen_turn, marked_unread)
                 SELECT id, ?1, NULL, 1 FROM threads WHERE id IN ({list}) AND true
                 ON CONFLICT (thread_id) DO UPDATE SET marked_unread = 1",
                &[&at],
                &values,
            )
        })
    }

    /// Pins or unpins every thread in one write ("Unpin All"); an id that is not a thread refuses
    /// the whole list.
    pub fn set_threads_pinned(
        &mut self,
        threads: &[ThreadId],
        pinned: bool,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let values = all_threads(tx, threads)?;
            let at = pinned.then(|| clock.now().as_millis());
            batch::execute(
                tx,
                "INSERT INTO thread_marks (thread_id, pinned_at)
                 SELECT id, ?1 FROM threads WHERE id IN ({list}) AND true
                 ON CONFLICT (thread_id) DO UPDATE SET pinned_at = excluded.pinned_at",
                &[&at],
                &values,
            )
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

/// The ids as parameters, once each, when every one is a thread; otherwise the first one missing
/// is [`DbError::NotFound`].
fn all_threads<'a>(
    tx: &Transaction<'_>,
    threads: &'a [ThreadId],
) -> Result<Vec<&'a dyn rusqlite::ToSql>, DbError> {
    let unique: Vec<&ThreadId> = threads
        .iter()
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let values: Vec<&dyn rusqlite::ToSql> = unique
        .iter()
        .map(|thread| (*thread).as_bytes() as &dyn rusqlite::ToSql)
        .collect();
    let found: HashSet<Vec<u8>> = batch::select(
        tx,
        "SELECT id FROM threads WHERE id IN ({list})",
        &[],
        &values,
        |row| row.get(0),
    )?
    .into_iter()
    .collect();
    if let Some(missing) = unique
        .iter()
        .find(|thread| !found.contains(thread.as_bytes().as_slice()))
    {
        return Err(DbError::NotFound {
            entity: "thread",
            id: missing.to_string(),
        });
    }
    Ok(values)
}
