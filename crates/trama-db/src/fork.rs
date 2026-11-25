//! The fork of a thread (L32, #142): a new thread, in the same checkout, that starts with the
//! transcript of another through one of its messages. The thread it came from does not change.

use std::collections::HashMap;

use rusqlite::{Transaction, params};
use trama_core::{CompactionId, MessageId, Thread, ThreadId, Timestamp, TurnId};

use crate::threads::load_thread;
use crate::turns::{ensure_accepts_prompt, load_message};
use crate::{Db, DbError};

/// What the person forked the thread for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ForkKind {
    /// To go on from a point of the conversation ("Fork Thread", "Send to Fork").
    Plain,
    /// To walk through the changes of the thread ("Start Review").
    Review,
}

impl ForkKind {
    const fn as_str(self) -> &'static str {
        match self {
            Self::Plain => "plain",
            Self::Review => "review",
        }
    }
}

/// The columns a copied turn keeps; the lease stays with the turn of the origin.
const TURN_COPY: &str = "turn_index, runner_id, provider_id, model_id, state, stop_reason, \
                         failure_category, failure_message, resume_at, input_tokens, \
                         output_tokens, cache_read_tokens, cache_write_tokens, started_at, \
                         finished_at, model_effort, cache_write_5m_tokens, \
                         cache_write_1h_tokens, agent_without_usage";

/// A turn of the origin that goes to the fork, and the last message of it that goes.
struct Copied {
    turn: TurnId,
    through_seq: Option<u32>,
}

impl Db {
    /// Forks the thread: a new thread in its workspace and checkout, with its title, that starts
    /// with its finished turns through the message `through`, inclusive, or with all of them.
    ///
    /// The fork shows below the thread, as its child, and the person counts as having seen it.
    /// The compactions of the copied messages go with them, so the fork's requests read the
    /// conversation as the origin's did. Nothing of the origin changes. A message of the open
    /// turn refuses with [`DbError::MessageNotForkable`], a message of another thread with
    /// [`DbError::NotFound`], and an archived thread or one with its checkout unavailable refuses
    /// as a prompt does.
    pub fn fork_thread(
        &mut self,
        origin: ThreadId,
        through: Option<MessageId>,
        kind: ForkKind,
    ) -> Result<Thread, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let source = load_thread(tx, origin)?;
            ensure_accepts_prompt(tx, &source)?;
            let copied = copied_turns(tx, origin, through)?;
            let fork = ThreadId::new();
            tx.execute(
                "INSERT INTO threads (id, workspace_id, checkout_id, title, archived,
                 mutation_version, created_at, updated_at, last_prompted_at)
                 VALUES (?1, ?2, ?3, ?4, 0, 0, ?5, ?5, ?6)",
                params![
                    fork.as_bytes(),
                    source.workspace_id.as_bytes(),
                    source.checkout_id.as_bytes(),
                    source.title,
                    now.as_millis(),
                    source.last_prompted_at.map(Timestamp::as_millis)
                ],
            )?;
            tx.execute(
                "INSERT INTO thread_forks (thread_id, parent_thread_id, kind, created_at)
                 VALUES (?1, ?2, ?3, ?4)",
                params![
                    fork.as_bytes(),
                    origin.as_bytes(),
                    kind.as_str(),
                    now.as_millis()
                ],
            )?;
            let mut copies = Copies::default();
            for turn in &copied {
                copy_turn(tx, fork, turn, &mut copies)?;
            }
            copy_compactions(tx, origin, fork, &copies)?;
            tx.execute(
                "INSERT INTO thread_reads (thread_id, opened_at, seen_turn)
                 VALUES (?1, ?2, (SELECT max(turn_index) FROM turns WHERE thread_id = ?1))",
                params![fork.as_bytes(), now.as_millis()],
            )?;
            load_thread(tx, fork)
        })
    }
}

/// The finished turns of the origin the fork takes, in order: through the turn of `through`,
/// whose messages go only through it, or all of them.
fn copied_turns(
    tx: &Transaction<'_>,
    origin: ThreadId,
    through: Option<MessageId>,
) -> Result<Vec<Copied>, DbError> {
    let last = match through {
        None => None,
        Some(id) => {
            let message = load_message(tx, id)?;
            if message.thread_id != origin {
                return Err(DbError::NotFound {
                    entity: "mensagem",
                    id: id.to_string(),
                });
            }
            let (index, finished): (u32, bool) = tx.query_row(
                "SELECT turn_index, finished_at IS NOT NULL FROM turns WHERE id = ?1",
                [message.turn_id.as_bytes()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            if !finished {
                return Err(DbError::MessageNotForkable {
                    message: id.to_string(),
                });
            }
            Some((index, message.seq))
        }
    };
    let mut statement = tx.prepare(
        "SELECT id, turn_index FROM turns
         WHERE thread_id = ?1 AND finished_at IS NOT NULL AND turn_index <= ?2
         ORDER BY turn_index",
    )?;
    let limit = last.map_or(i64::MAX, |(index, _)| i64::from(index));
    let rows = statement.query_map(params![origin.as_bytes(), limit], |row| {
        Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, u32>(1)?))
    })?;
    rows.map(|row| {
        let (id, index) = row?;
        Ok(Copied {
            turn: TurnId::from_bytes(&id)?,
            through_seq: last.filter(|(last, _)| *last == index).map(|(_, seq)| seq),
        })
    })
    .collect()
}

/// The ids of the origin's turns and messages the fork copied, by the copy's.
#[derive(Default)]
struct Copies {
    turns: HashMap<Vec<u8>, TurnId>,
    messages: HashMap<Vec<u8>, MessageId>,
}

/// Copies the turn into the fork, with its messages through the copied one.
fn copy_turn(
    tx: &Transaction<'_>,
    fork: ThreadId,
    copied: &Copied,
    copies: &mut Copies,
) -> Result<(), DbError> {
    let turn = TurnId::new();
    tx.execute(
        &format!(
            "INSERT INTO turns (id, thread_id, {TURN_COPY})
             SELECT ?1, ?2, {TURN_COPY} FROM turns WHERE id = ?3"
        ),
        params![turn.as_bytes(), fork.as_bytes(), copied.turn.as_bytes()],
    )?;
    copies.turns.insert(copied.turn.as_bytes().to_vec(), turn);
    let seq_limit = copied.through_seq.map_or(i64::MAX, i64::from);
    let mut statement =
        tx.prepare("SELECT id FROM messages WHERE turn_id = ?1 AND seq <= ?2 ORDER BY seq")?;
    let messages = statement
        .query_map(params![copied.turn.as_bytes(), seq_limit], |row| {
            row.get::<_, Vec<u8>>(0)
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for old in messages {
        let new = MessageId::new();
        tx.execute(
            "INSERT INTO messages (id, thread_id, turn_id, seq, role, content_json,
             content_version, created_at)
             SELECT ?1, ?2, ?3, seq, role, content_json, content_version, created_at
             FROM messages WHERE id = ?4",
            params![new.as_bytes(), fork.as_bytes(), turn.as_bytes(), old],
        )?;
        copies.messages.insert(old, new);
    }
    Ok(())
}

/// Copies the origin's compactions recorded in a copied turn over copied messages.
fn copy_compactions(
    tx: &Transaction<'_>,
    origin: ThreadId,
    fork: ThreadId,
    copies: &Copies,
) -> Result<(), DbError> {
    let mut statement = tx.prepare(
        "SELECT id, turn_id, through FROM thread_compactions WHERE thread_id = ?1
         ORDER BY created_at, id",
    )?;
    let compactions = statement
        .query_map([origin.as_bytes()], |row| {
            Ok((
                row.get::<_, Vec<u8>>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, Vec<u8>>(2)?,
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    for (id, turn, through) in compactions {
        let (Some(turn), Some(through)) = (copies.turns.get(&turn), copies.messages.get(&through))
        else {
            continue;
        };
        tx.execute(
            "INSERT INTO thread_compactions (id, thread_id, turn_id, through, content_json,
             content_version, created_at, without_usage)
             SELECT ?1, ?2, ?3, ?4, content_json, content_version, created_at, without_usage
             FROM thread_compactions WHERE id = ?5",
            params![
                CompactionId::new().as_bytes(),
                fork.as_bytes(),
                turn.as_bytes(),
                through.as_bytes(),
                id
            ],
        )?;
    }
    Ok(())
}
