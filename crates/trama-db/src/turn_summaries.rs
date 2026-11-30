//! What the card of the rail of messages reads besides the transcript (#171): the summary of each
//! finished turn and the messages the person bookmarked.

use std::collections::HashMap;

use rusqlite::{Transaction, params};
use trama_core::{MessageId, ThreadId, TurnId};

use crate::{Db, DbError};

impl Db {
    /// Saves a new or changed summary for a finished turn of the thread.
    pub fn save_turn_summary(
        &mut self,
        thread: ThreadId,
        turn: TurnId,
        summary: &str,
    ) -> Result<bool, DbError> {
        let summary = self.redacted_text(summary.trim());
        if summary.trim().is_empty() {
            return Ok(false);
        }
        self.write(|tx, clock| {
            let saved = tx.execute(
                "INSERT INTO turn_summaries (turn_id, summary, created_at)
                 SELECT id, ?3, ?4 FROM turns
                 WHERE id = ?1 AND thread_id = ?2 AND finished_at IS NOT NULL
                 ON CONFLICT (turn_id) DO UPDATE SET summary = excluded.summary,
                                                     created_at = excluded.created_at
                 WHERE turn_summaries.summary <> excluded.summary",
                params![
                    turn.as_bytes(),
                    thread.as_bytes(),
                    summary,
                    clock.now().as_millis()
                ],
            )?;
            if saved == 1 {
                note_rail_change(tx, thread)?;
            }
            Ok(saved == 1)
        })
    }

    /// Toggles the bookmark of the person's message in the write transaction.
    pub fn toggle_message_bookmark(
        &mut self,
        thread: ThreadId,
        message: MessageId,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            check_bookmark_message(tx, thread, message)?;
            let removed = tx.execute(
                "DELETE FROM message_bookmarks WHERE message_id = ?1",
                [message.as_bytes()],
            )?;
            if removed == 0 {
                tx.execute(
                    "INSERT INTO message_bookmarks (message_id, created_at) VALUES (?1, ?2)",
                    params![message.as_bytes(), clock.now().as_millis()],
                )?;
            }
            note_rail_change(tx, thread)
        })
    }
}

/// The desktop polls this version for changes in other processes. Rail metadata does not affect
/// the order of threads by activity.
fn note_rail_change(tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE threads SET mutation_version = mutation_version + 1 WHERE id = ?1",
        [thread.as_bytes()],
    )?;
    Ok(())
}

fn check_bookmark_message(
    tx: &Transaction<'_>,
    thread: ThreadId,
    message: MessageId,
) -> Result<(), DbError> {
    let found = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages WHERE id = ?1 AND thread_id = ?2 AND role = 'user')",
        params![message.as_bytes(), thread.as_bytes()],
        |row| row.get::<_, bool>(0),
    )?;
    if found {
        Ok(())
    } else {
        Err(DbError::NotFound {
            entity: "mensagem",
            id: message.to_string(),
        })
    }
}

/// The summary of each turn of the thread that has one.
pub fn load_summaries(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<TurnId, String>, DbError> {
    let mut statement = tx.prepare(
        "SELECT turn_summaries.turn_id, summary
         FROM turn_summaries JOIN turns ON turns.id = turn_summaries.turn_id
         WHERE turns.thread_id = ?1",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut summaries = HashMap::new();
    for row in rows {
        let (turn, summary) = row?;
        summaries.insert(TurnId::from_bytes(&turn)?, summary);
    }
    Ok(summaries)
}

/// The bookmarked messages of each turn of the thread, in the order of the turn.
pub fn load_bookmarks(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<TurnId, Vec<MessageId>>, DbError> {
    let mut statement = tx.prepare(
        "SELECT messages.turn_id, messages.id
         FROM message_bookmarks JOIN messages ON messages.id = message_bookmarks.message_id
         WHERE messages.thread_id = ?1 ORDER BY messages.turn_id, messages.seq",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
    })?;
    let mut bookmarks: HashMap<TurnId, Vec<MessageId>> = HashMap::new();
    for row in rows {
        let (turn, message) = row?;
        bookmarks
            .entry(TurnId::from_bytes(&turn)?)
            .or_default()
            .push(MessageId::from_bytes(&message)?);
    }
    Ok(bookmarks)
}
