//! Os marcadores da compactação da thread (H27), gravados no turno em que ela aconteceu.

use std::collections::HashMap;

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use trama_core::evolution;
use trama_core::{
    Compaction, CompactionContent, CompactionId, MessageId, MutationVersion, ThreadId, Timestamp,
    TurnId,
};

use crate::stored::non_negative;
use crate::threads::claim_version;
use crate::turns::load_open_turn;
use crate::{Db, DbError};

enum Target {
    Open(TurnId),
    Idle(ThreadId),
}

impl Db {
    /// Grava no turno aberto o marcador de uma compactação que troca as mensagens da thread até
    /// `through`, inclusive, pelo `content`. A mensagem pode ser de um turno anterior, mas precisa
    /// ser da thread do turno.
    pub fn record_compaction(
        &mut self,
        turn: TurnId,
        through: MessageId,
        content: CompactionContent,
        expected: MutationVersion,
    ) -> Result<Compaction, DbError> {
        self.insert_compaction(Target::Open(turn), through, content, false, expected)
    }

    /// Como [`Db::record_compaction`], com o marcador de uma compactação cujo pedido voltou sem
    /// uso, como uma resposta do Jev sem `usage` (J24).
    pub fn record_compaction_without_usage(
        &mut self,
        turn: TurnId,
        through: MessageId,
        content: CompactionContent,
        expected: MutationVersion,
    ) -> Result<Compaction, DbError> {
        self.insert_compaction(Target::Open(turn), through, content, true, expected)
    }

    /// Records the marker of a compaction the person asked for between turns ("Compact Now",
    /// #151), on the thread's last turn, which has ended. It replaces the thread's messages through
    /// `through`, inclusive. A thread with an open turn is refused with
    /// [`DbError::ThreadRunning`], and one without turns with [`DbError::NotFound`].
    pub fn record_idle_compaction(
        &mut self,
        thread: ThreadId,
        through: MessageId,
        content: CompactionContent,
        without_usage: bool,
        expected: MutationVersion,
    ) -> Result<Compaction, DbError> {
        self.insert_compaction(
            Target::Idle(thread),
            through,
            content,
            without_usage,
            expected,
        )
    }

    /// Whether a manual compaction was recorded on the preceding turn.
    pub fn follows_manual_compaction(&self, thread: ThreadId, index: u32) -> Result<bool, DbError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM turns t JOIN thread_compactions c ON c.turn_id = t.id
                             JOIN manual_compactions m ON m.id = c.id
                             WHERE c.thread_id = ?1 AND t.thread_id = ?1 AND t.turn_index = ?2)",
            params![thread.as_bytes(), i64::from(index) - 1],
            |row| row.get(0),
        )?)
    }

    /// Quantas compactações gravadas a partir de `since` ficaram sem uso.
    pub fn compactions_without_usage(&self, since: Timestamp) -> Result<u64, DbError> {
        compactions_without_usage_in(&self.conn, since, None)
    }

    fn insert_compaction(
        &mut self,
        target: Target,
        through: MessageId,
        content: CompactionContent,
        without_usage: bool,
        expected: MutationVersion,
    ) -> Result<Compaction, DbError> {
        let (version, json) = evolution::encode(&content)?;
        self.write(|tx, clock| {
            let now = clock.now();
            let (thread, turn, manual) = match target {
                Target::Open(turn) => (load_open_turn(tx, turn)?.thread_id, turn, false),
                Target::Idle(thread) => (thread, last_idle_turn(tx, thread)?, true),
            };
            claim_version(tx, thread, expected, now)?;
            if !in_thread(tx, through, thread)? {
                return Err(DbError::NotFound {
                    entity: "mensagem",
                    id: through.to_string(),
                });
            }
            let id = CompactionId::new();
            tx.execute(
                "INSERT INTO thread_compactions
                 (id, thread_id, turn_id, through, content_json, content_version, created_at,
                  without_usage)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    id.as_bytes(),
                    thread.as_bytes(),
                    turn.as_bytes(),
                    through.as_bytes(),
                    json,
                    version,
                    now.as_millis(),
                    without_usage,
                ],
            )?;
            if manual {
                tx.execute(
                    "INSERT INTO manual_compactions (id) VALUES (?1)",
                    [id.as_bytes()],
                )?;
            }
            Ok(Compaction {
                id,
                thread_id: thread,
                turn_id: turn,
                through,
                content: content.clone(),
                created_at: now,
            })
        })
    }
}

fn last_idle_turn(tx: &Transaction<'_>, thread: ThreadId) -> Result<TurnId, DbError> {
    if crate::turns::open_turn_id(tx, thread)?.is_some() {
        return Err(DbError::ThreadRunning {
            thread: thread.to_string(),
        });
    }
    let turn: Vec<u8> = tx
        .query_row(
            "SELECT id FROM turns WHERE thread_id = ?1 ORDER BY turn_index DESC LIMIT 1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "turno",
            id: thread.to_string(),
        })?;
    Ok(TurnId::from_bytes(&turn)?)
}

/// Se a mensagem existe e é da thread.
fn in_thread(tx: &Transaction<'_>, message: MessageId, thread: ThreadId) -> Result<bool, DbError> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM messages WHERE id = ?1 AND thread_id = ?2",
            params![message.as_bytes(), thread.as_bytes()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

pub fn latest_manual(conn: &Connection, thread: ThreadId) -> Result<Option<CompactionId>, DbError> {
    let id: Option<Vec<u8>> = conn
        .query_row(
            "SELECT c.id FROM thread_compactions c JOIN manual_compactions m ON m.id = c.id
             WHERE c.thread_id = ?1 ORDER BY c.rowid DESC LIMIT 1",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    id.map(|bytes| CompactionId::from_bytes(&bytes))
        .transpose()
        .map_err(Into::into)
}

/// Os marcadores da thread por turno, cada lista na ordem em que eles foram gravados.
#[derive(Default)]
pub struct LoadedCompactions {
    pub by_turn: HashMap<TurnId, Vec<Compaction>>,
    pub evolved: Vec<EvolvedCompaction>,
}

pub struct EvolvedCompaction {
    id: CompactionId,
    from: u32,
    content: CompactionContent,
}

pub fn load_compactions(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<LoadedCompactions, DbError> {
    let mut statement = tx.prepare(
        "SELECT id, turn_id, through, content_json, content_version, created_at
         FROM thread_compactions WHERE thread_id = ?1 ORDER BY created_at, rowid",
    )?;
    let rows = statement.query_map([thread.as_bytes()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, Vec<u8>>(2)?,
            row.get::<_, String>(3)?,
            row.get::<_, u32>(4)?,
            row.get::<_, i64>(5)?,
        ))
    })?;
    let mut compactions = LoadedCompactions::default();
    for row in rows {
        let (id, turn, through, json, version, created_at) = row?;
        let id = CompactionId::from_bytes(&id)?;
        let decoded = evolution::decode::<CompactionContent>(version, &json)?;
        if let Some(from) = decoded.evolved_from {
            compactions.evolved.push(EvolvedCompaction {
                id,
                from,
                content: decoded.value.clone(),
            });
        }
        let compaction = Compaction {
            id,
            thread_id: thread,
            turn_id: TurnId::from_bytes(&turn)?,
            through: MessageId::from_bytes(&through)?,
            content: decoded.value,
            created_at: Timestamp::from_millis(created_at),
        };
        compactions
            .by_turn
            .entry(compaction.turn_id)
            .or_default()
            .push(compaction);
    }
    Ok(compactions)
}

/// A evolução não muda o conteúdo lógico nem a `mutation_version` (D29).
pub fn rewrite(db: &Db, evolved: &[EvolvedCompaction]) -> Result<(), DbError> {
    if evolved.is_empty() {
        return Ok(());
    }
    db.rewrite(|tx| {
        for row in evolved {
            let (version, json) = evolution::encode(&row.content)?;
            tx.execute(
                "UPDATE thread_compactions SET content_json = ?1, content_version = ?2
                 WHERE id = ?3 AND content_version = ?4",
                params![json, version, row.id.as_bytes(), row.from],
            )?;
        }
        Ok(())
    })
}

/// Quantas compactações gravadas a partir de `since` ficaram sem uso, em todas as threads ou só em
/// `thread`.
pub fn compactions_without_usage_in(
    conn: &Connection,
    since: Timestamp,
    thread: Option<ThreadId>,
) -> Result<u64, DbError> {
    let count: i64 = conn.query_row(
        "SELECT count(*) FROM thread_compactions
         WHERE without_usage = 1 AND created_at >= ?1 AND (?2 IS NULL OR thread_id = ?2)",
        params![
            since.as_millis(),
            thread.map(|thread| thread.as_bytes().to_vec())
        ],
        |row| row.get(0),
    )?;
    non_negative("thread_compactions.without_usage", count)
}
