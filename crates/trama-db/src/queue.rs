//! A fila de mensagens de uma thread e o enviar agora.
//!
//! O banco guarda a fila e as operações sobre ela. Detectar a pausa do turno fica para o
//! runtime, que chama [`Db::deliver_queue`] quando o turno pausa.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    ContentBlock, Decoded, Message, ModelRef, MutationVersion, QueuedId, QueuedMessage, Role,
    ThreadId, Timestamp, Turn, TurnId, TurnState,
};

use crate::content::{self, Evolved};
use crate::threads::{claim_version, load_thread};
use crate::turns::{
    ensure_accepts_prompt, insert_message, load_turn, open_turn_with, set_turn_state,
};
use crate::{Db, DbError};

const QUEUE_COLUMNS: &str = "id, thread_id, seq, content_json, content_version, created_at";

struct RawQueued(Vec<u8>, Vec<u8>, u32, String, u32, i64);

impl RawQueued {
    /// A mensagem da fila, com o conteúdo evoluído até a versão atual do formato.
    fn into_queued(self) -> Result<Decoded<QueuedMessage>, DbError> {
        let content = content::decode(self.4, &self.3)?;
        Ok(Decoded {
            value: QueuedMessage {
                id: QueuedId::from_bytes(&self.0)?,
                thread_id: ThreadId::from_bytes(&self.1)?,
                seq: self.2,
                content: content.value,
                created_at: Timestamp::from_millis(self.5),
            },
            evolved_from: content.evolved_from,
        })
    }
}

fn read_queued(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawQueued> {
    Ok(RawQueued(
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

fn read_queue(
    conn: &rusqlite::Connection,
    thread: ThreadId,
) -> Result<Vec<Decoded<QueuedMessage>>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {QUEUE_COLUMNS} FROM queued_messages WHERE thread_id = ?1 ORDER BY seq"
    ))?;
    let rows = statement.query_map([thread.as_bytes()], read_queued)?;
    rows.map(|row| row?.into_queued()).collect()
}

/// Põe o conteúdo no fim da fila da thread.
pub(crate) fn enqueue(
    tx: &Transaction<'_>,
    thread: ThreadId,
    content: &[ContentBlock],
    now: Timestamp,
) -> Result<QueuedMessage, DbError> {
    let seq: u32 = tx.query_row(
        "SELECT COALESCE(MAX(seq) + 1, 0) FROM queued_messages WHERE thread_id = ?1",
        [thread.as_bytes()],
        |row| row.get(0),
    )?;
    let id = QueuedId::new();
    let (version, json) = content::encode(content)?;
    tx.execute(
        "INSERT INTO queued_messages (id, thread_id, seq, content_json, content_version,
         created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            id.as_bytes(),
            thread.as_bytes(),
            seq,
            json,
            version,
            now.as_millis()
        ],
    )?;
    Ok(QueuedMessage {
        id,
        thread_id: thread,
        seq,
        content: content.to_vec(),
        created_at: now,
    })
}

/// Tira todas as mensagens da fila da thread e devolve o conteúdo delas, na ordem da fila.
pub(crate) fn take_queue(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<Vec<Vec<ContentBlock>>, DbError> {
    let contents = read_queue(tx, thread)?
        .into_iter()
        .map(|queued| queued.value.content)
        .collect();
    tx.execute(
        "DELETE FROM queued_messages WHERE thread_id = ?1",
        [thread.as_bytes()],
    )?;
    Ok(contents)
}

fn open_turn_id(tx: &Transaction<'_>, thread: ThreadId) -> Result<Option<TurnId>, DbError> {
    let found: Option<Vec<u8>> = tx
        .query_row(
            "SELECT id FROM turns WHERE thread_id = ?1
             AND state IN ('pending', 'streaming', 'waiting')",
            [thread.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(found.map(|bytes| TurnId::from_bytes(&bytes)).transpose()?)
}

impl Db {
    /// A fila da thread, na ordem em que vai ser entregue.
    ///
    /// Como no transcript, um conteúdo gravado numa versão antiga do formato volta na versão
    /// atual e é regravado nela; se algum não chega à versão atual, nada é regravado.
    pub fn queue(&self, thread: ThreadId) -> Result<Vec<QueuedMessage>, DbError> {
        load_thread(&self.conn, thread)?;
        let queue = read_queue(&self.conn, thread)?;
        let evolved: Vec<_> = queue
            .iter()
            .filter_map(|queued| {
                queued.evolved_from.map(|from| Evolved {
                    id: *queued.value.id.as_bytes(),
                    from,
                    blocks: queued.value.content.clone(),
                })
            })
            .collect();
        content::rewrite(self, "queued_messages", &evolved)?;
        Ok(queue.into_iter().map(|queued| queued.value).collect())
    }

    /// Entrega a fila numa pausa do turno aberto: cada mensagem da fila vira uma mensagem `user`
    /// do turno, na ordem da fila, e sai da fila.
    ///
    /// Com a fila vazia nada é gravado e a `mutation_version` não sobe.
    pub fn deliver_queue(
        &mut self,
        turn: TurnId,
        expected: MutationVersion,
    ) -> Result<Vec<Message>, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_turn(tx, turn)?;
            if current.state.is_final() {
                return Err(DbError::TurnClosed {
                    turn: turn.to_string(),
                });
            }
            let contents = take_queue(tx, current.thread_id)?;
            if contents.is_empty() {
                return Ok(Vec::new());
            }
            claim_version(tx, current.thread_id, expected, now)?;
            contents
                .iter()
                .map(|content| insert_message(tx, &current, Role::User, content, now))
                .collect()
        })
    }

    /// Retira uma mensagem da fila antes de ela ser entregue.
    pub fn remove_queued(
        &mut self,
        id: QueuedId,
        expected: MutationVersion,
    ) -> Result<(), DbError> {
        self.write(|tx, clock| {
            let thread: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT thread_id FROM queued_messages WHERE id = ?1",
                    [id.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            let thread = thread.ok_or_else(|| DbError::NotFound {
                entity: "mensagem na fila",
                id: id.to_string(),
            })?;
            claim_version(tx, ThreadId::from_bytes(&thread)?, expected, clock.now())?;
            tx.execute("DELETE FROM queued_messages WHERE id = ?1", [id.as_bytes()])?;
            Ok(())
        })
    }

    /// Envia agora: cancela o turno aberto, mantendo as mensagens que ele já gravou, e abre um
    /// turno novo com as mensagens da fila seguidas da mensagem nova.
    ///
    /// Sem turno aberto, abre o turno novo do mesmo jeito.
    pub fn send_now(
        &mut self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        model: ModelRef,
        expected: MutationVersion,
    ) -> Result<(Turn, Vec<Message>), DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_thread(tx, thread)?;
            ensure_accepts_prompt(tx, &current)?;
            claim_version(tx, thread, expected, now)?;
            if let Some(open) = open_turn_id(tx, thread)? {
                load_turn(tx, open)?
                    .state
                    .check_transition(&TurnState::Cancelled)?;
                set_turn_state(tx, open, &TurnState::Cancelled, None, now)?;
            }
            let mut contents = take_queue(tx, thread)?;
            contents.push(content);
            open_turn_with(tx, thread, &model, &contents, now)
        })
    }
}
