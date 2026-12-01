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
use crate::skill_invocations::{InvokedSkill, record_invocations};
use crate::stored::unknown;
use crate::threads::{claim_version, load_thread};
use crate::turns::{
    ensure_accepts_prompt, insert_messages, load_open_turn, load_turn, open_turn_after_queue,
    open_turn_id, set_turn_state,
};
use crate::{Db, DbError, TurnEnvironments};

const QUEUE_COLUMNS: &str = "id, thread_id, seq, content_json, content_version, created_at, native_report_pending, skill_invocation";

struct RawQueued {
    id: Vec<u8>,
    thread_id: Vec<u8>,
    seq: u32,
    content: String,
    content_version: u32,
    created_at: i64,
    native_report_pending: bool,
    skill_invocation: Option<String>,
}

impl RawQueued {
    /// A mensagem da fila, com o conteúdo evoluído até a versão atual do formato.
    fn into_queued(self) -> Result<Decoded<QueuedMessage>, DbError> {
        let content = content::decode(self.content_version, &self.content)?;
        Ok(Decoded {
            value: QueuedMessage {
                id: QueuedId::from_bytes(&self.id)?,
                thread_id: ThreadId::from_bytes(&self.thread_id)?,
                seq: self.seq,
                content: content.value,
                created_at: Timestamp::from_millis(self.created_at),
            },
            evolved_from: content.evolved_from,
        })
    }
}

fn read_queued(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawQueued> {
    Ok(RawQueued {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        seq: row.get(2)?,
        content: row.get(3)?,
        content_version: row.get(4)?,
        created_at: row.get(5)?,
        native_report_pending: row.get(6)?,
        skill_invocation: row.get(7)?,
    })
}

fn raw_queue(conn: &rusqlite::Connection, thread: ThreadId) -> Result<Vec<RawQueued>, DbError> {
    let mut statement = conn.prepare(&format!(
        "SELECT {QUEUE_COLUMNS} FROM queued_messages WHERE thread_id = ?1 ORDER BY seq"
    ))?;
    let rows = statement.query_map([thread.as_bytes()], read_queued)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn read_queue(
    conn: &rusqlite::Connection,
    thread: ThreadId,
) -> Result<Vec<Decoded<QueuedMessage>>, DbError> {
    raw_queue(conn, thread)?
        .into_iter()
        .map(RawQueued::into_queued)
        .collect()
}

pub fn queued_by_id(
    conn: &rusqlite::Connection,
    id: QueuedId,
) -> Result<Option<QueuedMessage>, DbError> {
    conn.query_row(
        &format!("SELECT {QUEUE_COLUMNS} FROM queued_messages WHERE id = ?1"),
        [id.as_bytes()],
        read_queued,
    )
    .optional()?
    .map(|raw| Ok(raw.into_queued()?.value))
    .transpose()
}

/// Stores a prompt's metadata before another connection can take it from the queue.
pub fn record_prompt_metadata(
    tx: &Transaction<'_>,
    queued: QueuedId,
    (environments, skill): (Option<&TurnEnvironments>, Option<&InvokedSkill>),
) -> Result<(), DbError> {
    if let Some(skill) = skill {
        crate::skill_invocations::queue_invocation(tx, queued, skill)?;
    }
    if let Some(environments) = environments.filter(|record| !record.environments.is_empty()) {
        crate::turn_environments::record_queued_prompt(tx, queued, environments)?;
    }
    Ok(())
}

pub fn decode_queue(
    db: &Db,
    queue: Vec<Decoded<QueuedMessage>>,
) -> Result<Vec<QueuedMessage>, DbError> {
    let evolved: Vec<_> = queue
        .iter()
        .filter_map(|queued| {
            Evolved::of(
                queued.value.id.as_bytes(),
                queued.evolved_from,
                &queued.value.content,
            )
        })
        .collect();
    content::rewrite(db, "queued_messages", &evolved)?;
    Ok(queue.into_iter().map(|queued| queued.value).collect())
}

/// Põe o conteúdo no fim da fila da thread.
pub fn enqueue(
    tx: &Transaction<'_>,
    thread: ThreadId,
    content: &[ContentBlock],
    now: Timestamp,
) -> Result<QueuedMessage, DbError> {
    enqueue_at(tx, thread, content, now, next_position(tx, thread)?)
}

pub fn next_position(tx: &Transaction<'_>, thread: ThreadId) -> Result<u32, DbError> {
    Ok(tx.query_row(
        "SELECT COALESCE(MAX(seq) + 1, 0) FROM queued_messages WHERE thread_id = ?1",
        [thread.as_bytes()],
        |row| row.get(0),
    )?)
}

pub fn enqueue_at(
    tx: &Transaction<'_>,
    thread: ThreadId,
    content: &[ContentBlock],
    now: Timestamp,
    seq: u32,
) -> Result<QueuedMessage, DbError> {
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

/// Whether the thread has messages waiting in its queue.
pub fn has_queue(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM queued_messages WHERE thread_id = ?1)",
        [thread.as_bytes()],
        |row| row.get(0),
    )?)
}

/// Tira todas as mensagens da fila da thread e devolve o conteúdo delas, na ordem da fila.
pub fn take_queue(tx: &Transaction<'_>, thread: ThreadId) -> Result<QueueContents, DbError> {
    let queue = raw_queue(tx, thread)?;
    let skills = queue
        .iter()
        .filter_map(|queued| queued.skill_invocation.as_deref())
        .map(|json| {
            serde_json::from_str(json)
                .map_err(|error| unknown("queued_messages.skill_invocation", error))
        })
        .collect::<Result<_, _>>()?;
    let report = queue.iter().any(|queued| queued.native_report_pending);
    let contents = queue
        .into_iter()
        .map(|queued| Ok(queued.into_queued()?.value.content))
        .collect::<Result<_, DbError>>()?;
    tx.execute(
        "DELETE FROM queued_messages WHERE thread_id = ?1",
        [thread.as_bytes()],
    )?;
    Ok(QueueContents {
        contents,
        report,
        skills,
    })
}

pub struct QueueContents {
    pub contents: Vec<Vec<ContentBlock>>,
    pub report: bool,
    pub skills: Vec<InvokedSkill>,
}

impl Db {
    /// A fila da thread, na ordem em que vai ser entregue.
    ///
    /// Como no transcript, um conteúdo gravado numa versão antiga do formato volta na versão
    /// atual e é regravado nela, sem subir a `mutation_version` (D29); se algum não chega à
    /// versão atual, nada é regravado.
    pub fn queue(&self, thread: ThreadId) -> Result<Vec<QueuedMessage>, DbError> {
        let queue = self.read(|tx| {
            load_thread(tx, thread)?;
            read_queue(tx, thread)
        })?;
        decode_queue(self, queue)
    }

    /// Entrega a fila numa pausa do turno aberto: cada mensagem da fila vira uma mensagem `user`
    /// do turno, na ordem da fila, e sai da fila.
    ///
    /// Com a fila vazia nada é gravado e a `mutation_version` não sobe.
    /// Um enviar agora pendente mantém a fila para o substituto, sem entregá-la ao turno cancelado.
    pub fn deliver_queue(
        &mut self,
        turn: TurnId,
        expected: MutationVersion,
    ) -> Result<Vec<Message>, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            if crate::send_now::requested(tx, turn)? {
                return Ok(Vec::new());
            }
            let QueueContents {
                contents,
                report,
                skills,
            } = take_queue(tx, current.thread_id)?;
            if contents.is_empty() {
                return Ok(Vec::new());
            }
            claim_version(tx, current.thread_id, expected, now)?;
            if report {
                crate::native_subagents::expect_native_report(tx, turn)?;
            }
            record_invocations(tx, &current, &skills, now)?;
            insert_messages(tx, &current, Role::User, &contents, now)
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
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_thread(tx, thread)?;
            ensure_accepts_prompt(tx, &current)?;
            claim_version(tx, thread, expected, now)?;
            cancel_open(tx, thread, now)?;
            open_turn_after_queue(tx, thread, &model, content, now)
        })
    }
}

/// O envio direto também preserva um pedido cooperativo aceito antes dele.
fn cancel_open(tx: &Transaction<'_>, thread: ThreadId, now: Timestamp) -> Result<(), DbError> {
    if let Some(open) = open_turn_id(tx, thread)? {
        load_turn(tx, open)?
            .state
            .check_transition(&TurnState::Cancelled)?;
        set_turn_state(tx, open, &TurnState::Cancelled, None, now)?;
        if crate::send_now::requested(tx, open)? {
            crate::send_now::finish(tx, &load_turn(tx, open)?, now)?;
            if let Some(next) = open_turn_id(tx, thread)? {
                set_turn_state(tx, next, &TurnState::Cancelled, None, now)?;
            }
        }
    }
    Ok(())
}
