//! The Destaques of a thread (#149, L34): excerpts of its messages the person marked, each with an
//! optional note.

use rusqlite::{Transaction, params};
use trama_core::{Highlight, HighlightId, MessageId, ThreadId, Timestamp, highlight_note};

use crate::threads::load_thread;
use crate::turns::load_message;
use crate::{Db, DbError};

const COLUMNS: &str = "id, thread_id, message_id, excerpt, start, note, created_at";

type Row = (Vec<u8>, Vec<u8>, Vec<u8>, String, i64, Option<String>, i64);

fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Row> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    ))
}

fn into_highlight(
    (id, thread, message, excerpt, start, note, created_at): Row,
) -> Result<Highlight, DbError> {
    Ok(Highlight {
        id: HighlightId::from_bytes(&id)?,
        thread: ThreadId::from_bytes(&thread)?,
        message: MessageId::from_bytes(&message)?,
        excerpt,
        offset: usize::try_from(start).unwrap_or_default(),
        note,
        created_at: Timestamp::from_millis(created_at),
    })
}

/// The message, if it is one of the thread's.
fn message_of(tx: &Transaction<'_>, thread: ThreadId, message: MessageId) -> Result<(), DbError> {
    if load_message(tx, message)?.thread_id == thread {
        Ok(())
    } else {
        Err(DbError::NotFound {
            entity: "mensagem",
            id: message.to_string(),
        })
    }
}

impl Db {
    /// Keeps the excerpt of the thread's message, which starts at `offset` in the text the
    /// transcript shows with folds open. A blank note is none, a blank excerpt is refused with
    /// [`DbError::EmptyHighlight`], and a message of another thread is reported as not found.
    pub fn add_highlight(
        &mut self,
        thread: ThreadId,
        message: MessageId,
        excerpt: &str,
        offset: usize,
        note: Option<&str>,
    ) -> Result<Highlight, DbError> {
        if excerpt.trim().is_empty() {
            return Err(DbError::EmptyHighlight);
        }
        let excerpt = self.redacted_text(excerpt);
        let note = highlight_note(note).map(|note| self.redacted_text(&note));
        self.write(|tx, clock| {
            load_thread(tx, thread)?;
            message_of(tx, thread, message)?;
            let highlight = Highlight {
                id: HighlightId::new(),
                thread,
                message,
                excerpt,
                offset,
                note,
                created_at: clock.now(),
            };
            tx.execute(
                &format!(
                    "INSERT INTO thread_highlights ({COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)"
                ),
                params![
                    highlight.id.as_bytes(),
                    thread.as_bytes(),
                    message.as_bytes(),
                    highlight.excerpt,
                    i64::try_from(offset).unwrap_or(i64::MAX),
                    highlight.note,
                    highlight.created_at.as_millis(),
                ],
            )?;
            Ok(highlight)
        })
    }

    /// The highlights of the thread, the newest first, as the reference's panel lists them.
    pub fn thread_highlights(&self, thread: ThreadId) -> Result<Vec<Highlight>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(&format!(
                "SELECT {COLUMNS} FROM thread_highlights WHERE thread_id = ?1
                 ORDER BY created_at DESC, rowid DESC"
            ))?;
            let rows = statement.query_map([thread.as_bytes()], read)?;
            rows.map(|row| into_highlight(row?)).collect()
        })
    }

    /// Deletes the thread's highlight; `false` when it had no such highlight.
    pub fn delete_highlight(
        &mut self,
        thread: ThreadId,
        highlight: HighlightId,
    ) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let deleted = tx.execute(
                "DELETE FROM thread_highlights WHERE id = ?1 AND thread_id = ?2",
                params![highlight.as_bytes(), thread.as_bytes()],
            )?;
            Ok(deleted == 1)
        })
    }
}
