//! Os marcadores da compactação da thread (H27), gravados no turno em que ela aconteceu.

use std::collections::HashMap;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::evolution;
use trama_core::{
    Compaction, CompactionContent, CompactionId, MessageId, MutationVersion, ThreadId, Timestamp,
    TurnId,
};

use crate::threads::claim_version;
use crate::turns::load_open_turn;
use crate::{Db, DbError};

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
        let (version, json) = evolution::encode(&content)?;
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            if !in_thread(tx, through, current.thread_id)? {
                return Err(DbError::NotFound {
                    entity: "mensagem",
                    id: through.to_string(),
                });
            }
            claim_version(tx, current.thread_id, expected, now)?;
            let id = CompactionId::new();
            tx.execute(
                "INSERT INTO thread_compactions
                 (id, thread_id, turn_id, through, content_json, content_version, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    id.as_bytes(),
                    current.thread_id.as_bytes(),
                    turn.as_bytes(),
                    through.as_bytes(),
                    json,
                    version,
                    now.as_millis(),
                ],
            )?;
            Ok(Compaction {
                id,
                thread_id: current.thread_id,
                turn_id: turn,
                through,
                content: content.clone(),
                created_at: now,
            })
        })
    }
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

/// Os marcadores da thread por turno, cada lista na ordem em que eles foram gravados.
pub fn load_compactions(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<TurnId, Vec<Compaction>>, DbError> {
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
    let mut compactions: HashMap<TurnId, Vec<Compaction>> = HashMap::new();
    for row in rows {
        let (id, turn, through, json, version, created_at) = row?;
        let compaction = Compaction {
            id: CompactionId::from_bytes(&id)?,
            thread_id: thread,
            turn_id: TurnId::from_bytes(&turn)?,
            through: MessageId::from_bytes(&through)?,
            content: evolution::decode::<CompactionContent>(version, &json)?.value,
            created_at: Timestamp::from_millis(created_at),
        };
        compactions
            .entry(compaction.turn_id)
            .or_default()
            .push(compaction);
    }
    Ok(compactions)
}
