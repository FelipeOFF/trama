//! Turnos, mensagens e o runner local.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use rusqlite::{OptionalExtension, ToSql, Transaction, params};
use trama_core::{
    Availability, CacheWriteSplit, CheckoutId, Compaction, CompactionId, ContentBlock, Decoded,
    LeaseOwnerId, Message, MessageId, ModelRef, MutationVersion, QueuedMessage, Role, Runner,
    RunnerId, RunnerKind, Thread, ThreadId, ThreadStatus, Timestamp, TokenUsage, Turn, TurnId,
    TurnState,
};

use crate::children::SubagentLimits;
use crate::compactions::{self, load_compactions};
use crate::content::{self, Evolved};
use crate::leases::{UNCLAIMED_LEASE, after, pass_lease, write_lease};
use crate::queue::{decode_queue, enqueue, read_queue, take_queue};
use crate::stored::{non_negative, parse, saturated, unknown};
use crate::threads::{claim_version, load_thread};
use crate::workspaces::availability_of;
use crate::{Db, DbError, usage};

pub const TURN_COLUMNS: &str = "id, thread_id, turn_index, runner_id, provider_id, model_id, state, \
                            stop_reason, failure_category, failure_message, resume_at, \
                            input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, \
                            started_at, finished_at, model_effort, cache_write_5m_tokens, \
                            cache_write_1h_tokens";
pub const MESSAGE_COLUMNS: &str =
    "id, thread_id, turn_id, seq, role, content_json, content_version, created_at";

/// O transcript de uma thread: os turnos em ordem, cada um com as suas mensagens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transcript {
    pub thread: Thread,
    /// Os turnos, pela posição na thread.
    pub turns: Vec<TurnRecord>,
}

/// The title and ordered messages of a thread mentioned in a prompt.
#[derive(Debug)]
pub struct MentionedConversation {
    pub title: Option<String>,
    pub messages: Vec<Message>,
}

/// The checkout and model to use when preparing an auxiliary request for a thread.
#[derive(Debug)]
pub struct ThreadModelContext {
    pub checkout: CheckoutId,
    pub workspace_root: Option<PathBuf>,
    pub latest_model: Option<ModelRef>,
}

/// Um turno, as suas mensagens e os marcadores das compactações feitas nele, em ordem.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TurnRecord {
    pub turn: Turn,
    /// As mensagens do turno, pela posição.
    pub messages: Vec<Message>,
    /// Os marcadores das compactações do turno, na ordem em que foram gravados (H27).
    pub compactions: Vec<Compaction>,
    /// How many images in this turn the selected model could not receive.
    #[serde(default)]
    pub images_not_sent: usize,
    /// How long each tool call of the turn ran, in milliseconds, by its `tool_use_id` (#137).
    #[serde(default)]
    pub tool_durations: BTreeMap<String, u64>,
    /// What the person asked and what the agent did in the turn, in a sentence of the auxiliary
    /// model, once the turn ended (#171).
    #[serde(default)]
    pub summary: Option<String>,
    /// The messages of the turn the person bookmarked (#171), in order.
    #[serde(default)]
    pub bookmarks: Vec<MessageId>,
}

/// As colunas de estado de um turno: estado, motivo de parada, categoria, mensagem e volta.
struct StateColumns {
    state: &'static str,
    stop: Option<&'static str>,
    category: Option<&'static str>,
    message: Option<String>,
    resume_at: Option<i64>,
}

fn state_columns(state: &TurnState) -> StateColumns {
    let mut columns = StateColumns {
        state: state.as_str(),
        stop: None,
        category: None,
        message: None,
        resume_at: None,
    };
    match state {
        TurnState::Waiting { resume_at } => columns.resume_at = Some(resume_at.as_millis()),
        TurnState::Completed { stop } => columns.stop = Some(stop.as_str()),
        TurnState::Failed {
            category,
            message,
            resume_at,
        } => {
            columns.category = Some(category.as_str());
            columns.message = Some(message.clone());
            columns.resume_at = resume_at.map(Timestamp::as_millis);
        }
        TurnState::Pending | TurnState::Streaming | TurnState::Cancelled => {}
    }
    columns
}

pub struct RawTurn {
    id: Vec<u8>,
    thread_id: Vec<u8>,
    index: u32,
    runner_id: Vec<u8>,
    model: RawModel,
    state: String,
    stop: Option<String>,
    category: Option<String>,
    message: Option<String>,
    resume_at: Option<i64>,
    usage: Option<RawUsage>,
    started_at: i64,
    finished_at: Option<i64>,
}

struct RawModel {
    provider_id: String,
    model_id: String,
    effort: Option<String>,
}

impl RawModel {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            provider_id: row.get(4)?,
            model_id: row.get(5)?,
            effort: row.get(17)?,
        })
    }

    fn into_model(self) -> Result<ModelRef, DbError> {
        Ok(ModelRef {
            provider_id: self.provider_id,
            model_id: self.model_id,
            effort: self
                .effort
                .as_deref()
                .map(|effort| parse("turns.model_effort", effort))
                .transpose()?,
        })
    }
}

/// O uso de tokens como está gravado.
struct RawUsage {
    input: i64,
    output: i64,
    cache_read: i64,
    cache_write: i64,
    /// As parcelas da gravação, de 5 min e de 1 h; vazias num turno gravado antes delas.
    split: Option<(i64, i64)>,
}

impl RawUsage {
    fn into_usage(self) -> Result<TokenUsage, DbError> {
        Ok(TokenUsage {
            input: non_negative("turns.input_tokens", self.input)?,
            output: non_negative("turns.output_tokens", self.output)?,
            cache_read: non_negative("turns.cache_read_tokens", self.cache_read)?,
            cache_write: non_negative("turns.cache_write_tokens", self.cache_write)?,
            cache_write_split: self
                .split
                .map(|(five_minutes, one_hour)| {
                    Ok::<_, DbError>(CacheWriteSplit {
                        five_minutes: non_negative("turns.cache_write_5m_tokens", five_minutes)?,
                        one_hour: non_negative("turns.cache_write_1h_tokens", one_hour)?,
                    })
                })
                .transpose()?,
        })
    }
}

pub fn read_turn(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawTurn> {
    Ok(RawTurn {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        index: row.get(2)?,
        runner_id: row.get(3)?,
        model: RawModel::read(row)?,
        state: row.get(6)?,
        stop: row.get(7)?,
        category: row.get(8)?,
        message: row.get(9)?,
        resume_at: row.get(10)?,
        usage: read_usage(row)?,
        started_at: row.get(15)?,
        finished_at: row.get(16)?,
    })
}

fn read_usage(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<RawUsage>> {
    let input: Option<i64> = row.get(11)?;
    Ok(match input {
        Some(input) => Some(RawUsage {
            input,
            output: row.get(12)?,
            cache_read: row.get(13)?,
            cache_write: row.get(14)?,
            split: match (row.get(18)?, row.get(19)?) {
                (Some(five_minutes), Some(one_hour)) => Some((five_minutes, one_hour)),
                _ => None,
            },
        }),
        None => None,
    })
}

impl RawTurn {
    /// The thread of the turn.
    pub(crate) fn thread(&self) -> Result<ThreadId, DbError> {
        Ok(ThreadId::from_bytes(&self.thread_id)?)
    }

    /// Whether the turn ended cancelled.
    pub(crate) fn cancelled(&self) -> bool {
        self.state == "cancelled"
    }

    /// The thread's status from this turn, its last, and when the usage limit it waits for
    /// resets, if it waits.
    pub(crate) fn thread_status(
        &self,
    ) -> Result<(ThreadId, (ThreadStatus, Option<Timestamp>)), DbError> {
        let thread = self.thread()?;
        let state = self.state()?;
        let resume_at = match state {
            TurnState::Waiting { resume_at } => Some(resume_at),
            _ => None,
        };
        Ok((thread, (ThreadStatus::derive(Some(&state)), resume_at)))
    }

    fn state(&self) -> Result<TurnState, DbError> {
        let resume_at = self.resume_at.map(Timestamp::from_millis);
        Ok(match self.state.as_str() {
            "pending" => TurnState::Pending,
            "streaming" => TurnState::Streaming,
            "waiting" => TurnState::Waiting {
                resume_at: resume_at.ok_or_else(|| unknown("turns.resume_at", "NULL"))?,
            },
            "completed" => TurnState::Completed {
                stop: parse(
                    "turns.stop_reason",
                    self.stop.as_deref().unwrap_or_default(),
                )?,
            },
            "cancelled" => TurnState::Cancelled,
            "failed" => TurnState::Failed {
                category: parse(
                    "turns.failure_category",
                    self.category.as_deref().unwrap_or_default(),
                )?,
                message: self.message.clone().unwrap_or_default(),
                resume_at,
            },
            other => return Err(unknown("turns.state", other)),
        })
    }

    pub(crate) fn into_turn(self) -> Result<Turn, DbError> {
        let state = self.state()?;
        Ok(Turn {
            id: TurnId::from_bytes(&self.id)?,
            thread_id: ThreadId::from_bytes(&self.thread_id)?,
            index: self.index,
            runner_id: RunnerId::from_bytes(&self.runner_id)?,
            model: self.model.into_model()?,
            state,
            usage: self.usage.map(RawUsage::into_usage).transpose()?,
            started_at: Timestamp::from_millis(self.started_at),
            finished_at: self.finished_at.map(Timestamp::from_millis),
        })
    }
}

pub struct RawMessage {
    id: Vec<u8>,
    thread_id: Vec<u8>,
    turn_id: Vec<u8>,
    seq: u32,
    role: String,
    content: String,
    content_version: u32,
    created_at: i64,
}

pub fn read_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawMessage> {
    Ok(RawMessage {
        id: row.get(0)?,
        thread_id: row.get(1)?,
        turn_id: row.get(2)?,
        seq: row.get(3)?,
        role: row.get(4)?,
        content: row.get(5)?,
        content_version: row.get(6)?,
        created_at: row.get(7)?,
    })
}

impl RawMessage {
    /// A mensagem, com o conteúdo evoluído até a versão atual do formato.
    pub(crate) fn into_message(self) -> Result<Decoded<Message>, DbError> {
        let content = content::decode(self.content_version, &self.content)?;
        Ok(Decoded {
            value: Message {
                id: MessageId::from_bytes(&self.id)?,
                thread_id: ThreadId::from_bytes(&self.thread_id)?,
                turn_id: TurnId::from_bytes(&self.turn_id)?,
                seq: self.seq,
                role: parse("messages.role", &self.role)?,
                content: content.value,
                created_at: Timestamp::from_millis(self.created_at),
            },
            evolved_from: content.evolved_from,
        })
    }
}

pub fn load_turn(conn: &rusqlite::Connection, id: TurnId) -> Result<Turn, DbError> {
    conn.query_row(
        &format!("SELECT {TURN_COLUMNS} FROM turns WHERE id = ?1"),
        [id.as_bytes()],
        read_turn,
    )
    .optional()?
    .ok_or_else(|| DbError::NotFound {
        entity: "turno",
        id: id.to_string(),
    })?
    .into_turn()
}

fn load_runner(tx: &Transaction<'_>) -> Result<Option<Runner>, DbError> {
    let found: Option<(Vec<u8>, String, i64)> = tx
        .query_row(
            "SELECT id, name, created_at FROM runners WHERE kind = 'local'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    found
        .map(|(id, name, created_at)| {
            Ok(Runner {
                id: RunnerId::from_bytes(&id)?,
                kind: RunnerKind::Local,
                name,
                created_at: Timestamp::from_millis(created_at),
            })
        })
        .transpose()
}

/// O runner local, criado na primeira vez em que é pedido.
pub fn local_runner_in(tx: &Transaction<'_>, now: Timestamp) -> Result<Runner, DbError> {
    if let Some(runner) = load_runner(tx)? {
        return Ok(runner);
    }
    tx.execute(
        "INSERT INTO runners (id, kind, name, created_at) VALUES (?1, 'local', 'local', ?2)",
        params![RunnerId::new().as_bytes(), now.as_millis()],
    )?;
    load_runner(tx)?.ok_or_else(|| DbError::NotFound {
        entity: "runner",
        id: "local".to_owned(),
    })
}

/// Grava as mensagens no fim do turno, na ordem dada, com o mesmo papel.
///
/// O próximo `seq` do turno é lido uma vez, e cada mensagem entra com `seq` seguido pelo mesmo
/// statement preparado.
pub fn insert_messages(
    tx: &Transaction<'_>,
    turn: &Turn,
    role: Role,
    contents: &[Vec<ContentBlock>],
    now: Timestamp,
) -> Result<Vec<Message>, DbError> {
    let base: u32 = tx.query_row(
        "SELECT COALESCE(MAX(seq) + 1, 0) FROM messages WHERE turn_id = ?1",
        [turn.id.as_bytes()],
        |row| row.get(0),
    )?;
    let mut statement = tx.prepare(
        "INSERT INTO messages (id, thread_id, turn_id, seq, role, content_json, content_version,
         created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
    )?;
    let mut messages = Vec::with_capacity(contents.len());
    for (seq, content) in (base..).zip(contents) {
        let id = MessageId::new();
        let (version, json) = content::encode(content)?;
        statement.execute(params![
            id.as_bytes(),
            turn.thread_id.as_bytes(),
            turn.id.as_bytes(),
            seq,
            role.as_str(),
            json,
            version,
            now.as_millis()
        ])?;
        messages.push(Message {
            id,
            thread_id: turn.thread_id,
            turn_id: turn.id,
            seq,
            role,
            content: content.clone(),
            created_at: now,
        });
    }
    Ok(messages)
}

/// Uma mensagem pelo id.
pub fn load_message(tx: &Transaction<'_>, id: MessageId) -> Result<Message, DbError> {
    Ok(tx
        .query_row(
            &format!("SELECT {MESSAGE_COLUMNS} FROM messages WHERE id = ?1"),
            [id.as_bytes()],
            read_message,
        )
        .optional()?
        .ok_or_else(|| DbError::NotFound {
            entity: "mensagem",
            id: id.to_string(),
        })?
        .into_message()?
        .value)
}

/// Troca o conteúdo da mensagem, mantendo a posição e o instante de criação.
fn replace_content(
    tx: &Transaction<'_>,
    mut message: Message,
    content: Vec<ContentBlock>,
) -> Result<Message, DbError> {
    let (version, json) = content::encode(&content)?;
    tx.execute(
        "UPDATE messages SET content_json = ?2, content_version = ?3 WHERE id = ?1",
        params![message.id.as_bytes(), json, version],
    )?;
    message.content = content;
    Ok(message)
}

/// A mensagem do assistente que fecha um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnReply {
    /// Grava uma mensagem nova no fim do turno; sem blocos, nenhuma mensagem é gravada.
    Append(Vec<ContentBlock>),
    /// Troca no lugar o conteúdo do parcial já gravado no turno. Sem blocos, o parcial sai do
    /// turno, como o de uma tentativa descartada sem nada depois dela.
    Replace {
        /// O parcial gravado no turno.
        message: MessageId,
        content: Vec<ContentBlock>,
    },
}

fn submit_in(
    tx: &Transaction<'_>,
    thread: ThreadId,
    content: Vec<ContentBlock>,
    model: &ModelRef,
    expected: MutationVersion,
    owner: Option<LeaseOwnerId>,
    now: Timestamp,
) -> Result<Submitted, DbError> {
    let current = load_thread(tx, thread)?;
    ensure_accepts_prompt(tx, &current)?;
    let has_open_turn = open_turn_id(tx, thread)?.is_some();
    claim_version(tx, thread, expected, now)?;
    if has_open_turn {
        return Ok(Submitted::Queued(enqueue(tx, thread, &content, now)?));
    }
    let (turn, mut messages) = open_turn_after_queue(tx, thread, model, content, now)?;
    if let Some(owner) = owner {
        write_lease(tx, turn.id, owner, after(now, UNCLAIMED_LEASE))?;
    }
    let message = messages
        .pop()
        .ok_or_else(|| unknown("messages", "o prompt não gerou mensagem"))?;
    Ok(Submitted::Started {
        turn: Box::new(turn),
        message: Box::new(message),
    })
}

fn clear_queued_native_stop(tx: &Transaction<'_>, thread: ThreadId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE thread_children SET native_start_stop_by_agent = NULL
         WHERE thread_id = ?1 AND native_start_stop_by_agent IS NOT NULL",
        [thread.as_bytes()],
    )?;
    Ok(())
}

fn carry_queued_native_stop(
    tx: &Transaction<'_>,
    child: ThreadId,
    turn: TurnId,
) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_stop_by_agent = (
            SELECT native_start_stop_by_agent FROM thread_children WHERE thread_id = ?1
         ) WHERE id = ?2",
        params![child.as_bytes(), turn.as_bytes()],
    )?;
    clear_queued_native_stop(tx, child)
}

fn record_unstarted_native_outcome(
    tx: &Transaction<'_>,
    turn: &Turn,
    state: &TurnState,
    now: Timestamp,
) -> Result<(), DbError> {
    set_turn_state(tx, turn.id, state, None, now)?;
    if matches!(state, TurnState::Failed { .. }) {
        mark_native_start_failed(tx, turn.id)?;
        clear_queued_native_stop(tx, turn.thread_id)
    } else {
        carry_queued_native_stop(tx, turn.thread_id, turn.id)
    }
}

/// Opens a native child's first turn with its task, reserved for `owner`, owing its parent the
/// report and with any stop requested while it waited.
fn open_native_task(
    tx: &Transaction<'_>,
    child: ThreadId,
    content: Vec<ContentBlock>,
    model: &ModelRef,
    (expected, owner, now): (MutationVersion, LeaseOwnerId, Timestamp),
) -> Result<Submitted, DbError> {
    let current = load_thread(tx, child)?;
    ensure_accepts_prompt(tx, &current)?;
    claim_version(tx, child, expected, now)?;
    // The first assignment precedes messages queued while the child waited.
    let (turn, mut messages) = open_turn_with(tx, child, model, &[content], now)?;
    let message = messages
        .pop()
        .ok_or_else(|| unknown("messages", "the task has no prompt"))?;
    write_lease(tx, turn.id, owner, after(now, UNCLAIMED_LEASE))?;
    expect_native_report(tx, turn.id)?;
    // A stop can arrive after the scheduler inspected the queue, before this transaction.
    carry_queued_native_stop(tx, child, turn.id)?;
    Ok(Submitted::Started {
        turn: Box::new(turn),
        message: Box::new(message),
    })
}

struct NativePromptWrite {
    thread: ThreadId,
    content: Vec<ContentBlock>,
    expected: MutationVersion,
    report: bool,
    now: Timestamp,
}

impl NativePromptWrite {
    /// Leaves the prompt in the child's queue when it cannot open the child's turn now: the
    /// child has no first turn yet, and the prompt waits for it (L122), or a slot of the limits
    /// is not free for it, as when the running children fill a limit or other children wait in
    /// the queue before it (L113). A deferred prompt queues the child for a slot, claimed by
    /// `owner`.
    fn defer(
        &self,
        tx: &Transaction<'_>,
        parent: ThreadId,
        limits: SubagentLimits,
        owner: LeaseOwnerId,
    ) -> Result<Option<NativePrompt>, DbError> {
        if open_turn_id(tx, self.thread)?.is_some() {
            return Ok(None);
        }
        if !has_turns(tx, self.thread)? {
            return Ok(Some(NativePrompt::Submitted(Submitted::Queued(
                self.enqueue(tx)?,
            ))));
        }
        if !crate::children::running_subagents(tx, self.now)?.admits(parent, limits)
            || crate::subagent_queue::has_waiting(tx)?
        {
            let message = self.enqueue(tx)?;
            crate::subagent_queue::queue_in(
                tx,
                (self.thread, parent),
                None,
                Some((owner, after(self.now, UNCLAIMED_LEASE))),
                self.now,
            )?;
            return Ok(Some(NativePrompt::Deferred(message)));
        }
        Ok(None)
    }

    fn enqueue(&self, tx: &Transaction<'_>) -> Result<QueuedMessage, DbError> {
        ensure_accepts_prompt(tx, &load_thread(tx, self.thread)?)?;
        claim_version(tx, self.thread, self.expected, self.now)?;
        let message = enqueue(tx, self.thread, &self.content, self.now)?;
        if self.report {
            expect_queued_report(tx, &message)?;
        }
        Ok(message)
    }

    fn submit(
        self,
        tx: &Transaction<'_>,
        model: &ModelRef,
        owner: LeaseOwnerId,
    ) -> Result<Submitted, DbError> {
        let submitted = submit_in(
            tx,
            self.thread,
            self.content,
            model,
            self.expected,
            Some(owner),
            self.now,
        )?;
        if self.report {
            match &submitted {
                Submitted::Started { turn, .. } => expect_native_report(tx, turn.id)?,
                Submitted::Queued(message) => expect_queued_report(tx, message)?,
            }
        }
        Ok(submitted)
    }
}

fn native_stop(tx: &Transaction<'_>, turn: TurnId) -> Result<Option<bool>, DbError> {
    tx.query_row(
        "SELECT native_stop_by_agent FROM turns WHERE id = ?1",
        [turn.as_bytes()],
        |row| row.get(0),
    )
    .map_err(DbError::from)
}

impl Db {
    /// Requests cooperative cancellation of the open native turn or its queued first task.
    pub fn request_native_stop(
        &mut self,
        child: ThreadId,
        by_agent: bool,
    ) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let open = tx.execute(
                "UPDATE turns SET native_stop_by_agent = COALESCE(native_stop_by_agent, ?2),
                                  native_report_pending = 1
                 WHERE thread_id = ?1 AND finished_at IS NULL
                   AND EXISTS (SELECT 1 FROM thread_children
                               WHERE thread_id = ?1 AND profile IS NOT NULL)",
                params![child.as_bytes(), by_agent],
            )?;
            if open > 0 {
                return Ok(true);
            }
            Ok(tx.execute(
                "UPDATE thread_children
                 SET native_start_stop_by_agent = COALESCE(native_start_stop_by_agent, ?2)
                 WHERE thread_id = ?1 AND profile IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1)",
                params![child.as_bytes(), by_agent],
            )? > 0)
        })
    }

    /// Stop requests for children whose first turn is still queued.
    pub fn queued_native_stops(&self) -> Result<Vec<(ThreadId, bool)>, DbError> {
        self.read(|tx| {
            let mut statement = tx.prepare(
                "SELECT thread_id, native_start_stop_by_agent FROM thread_children
                 WHERE native_start_stop_by_agent IS NOT NULL",
            )?;
            statement
                .query_map([], |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get(1)?)))?
                .map(|row| {
                    let (thread, by_agent) = row?;
                    Ok((ThreadId::from_bytes(&thread)?, by_agent))
                })
                .collect()
        })
    }

    /// Whether a parent agent, rather than a person, requested the stop of this turn.
    pub fn native_stop_by_agent(&self, turn: TurnId) -> Result<bool, DbError> {
        self.read(|tx| Ok(native_stop(tx, turn)?.unwrap_or(false)))
    }

    /// Whether a native subagent's turn failed before it could start.
    pub fn native_start_failed(&self, turn: TurnId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT native_start_failed FROM turns WHERE id = ?1",
                [turn.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// A resposta sem os segredos do conjunto de redação.
    /// O estado com a mensagem de uma falha redigida: a do provider pode citar o que o request
    /// levou.
    fn redacted_state(&self, state: TurnState) -> TurnState {
        match state {
            TurnState::Failed {
                category,
                message,
                resume_at,
            } => TurnState::Failed {
                category,
                message: self.redacted_text(&message),
                resume_at,
            },
            other => other,
        }
    }

    pub(crate) fn redacted_reply(&self, reply: TurnReply) -> TurnReply {
        match reply {
            TurnReply::Append(content) => TurnReply::Append(self.redacted(content)),
            TurnReply::Replace { message, content } => TurnReply::Replace {
                message,
                content: self.redacted(content),
            },
        }
    }
}

/// Grava a mensagem que fecha a resposta do turno.
pub fn write_reply(
    tx: &Transaction<'_>,
    turn: &Turn,
    reply: TurnReply,
    now: Timestamp,
) -> Result<(), DbError> {
    match reply {
        TurnReply::Append(content) if content.is_empty() => {}
        TurnReply::Append(content) => {
            insert_messages(tx, turn, Role::Assistant, &[content], now)?;
        }
        TurnReply::Replace { message, content } => {
            let saved = load_message(tx, message)?;
            if saved.turn_id != turn.id {
                return Err(DbError::NotFound {
                    entity: "mensagem",
                    id: message.to_string(),
                });
            }
            if content.is_empty() {
                tx.execute(
                    "DELETE FROM thread_highlights WHERE message_id = ?1",
                    [message.as_bytes()],
                )?;
                tx.execute("DELETE FROM messages WHERE id = ?1", [message.as_bytes()])?;
            } else {
                replace_content(tx, saved, content)?;
            }
        }
    }
    Ok(())
}

/// Por que a thread recusa prompt agora, se recusa: arquivada ou de checkout indisponível.
fn prompt_refusal(tx: &Transaction<'_>, thread: &Thread) -> Result<Option<DbError>, DbError> {
    if thread.archived {
        return Ok(Some(DbError::ThreadArchived {
            thread: thread.id.to_string(),
        }));
    }
    if availability_of(tx, thread.checkout_id)? == Availability::Unavailable {
        return Ok(Some(DbError::CheckoutUnavailable {
            checkout: thread.checkout_id.to_string(),
        }));
    }
    Ok(None)
}

/// Recusa prompt numa thread arquivada ou de checkout indisponível.
pub fn ensure_accepts_prompt(tx: &Transaction<'_>, thread: &Thread) -> Result<(), DbError> {
    prompt_refusal(tx, thread)?.map_or(Ok(()), Err)
}

/// O turno aberto da thread, se houver; há no máximo um.
pub fn open_turn_id(tx: &Transaction<'_>, thread: ThreadId) -> Result<Option<TurnId>, DbError> {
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

/// O turno, se ele ainda está aberto; um turno em estado final não recebe mensagens.
pub fn load_open_turn(tx: &Transaction<'_>, id: TurnId) -> Result<Turn, DbError> {
    let turn = load_turn(tx, id)?;
    if turn.state.is_final() {
        return Err(DbError::TurnClosed {
            turn: id.to_string(),
        });
    }
    Ok(turn)
}

/// O que aconteceu com um prompt enviado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Submitted {
    /// A thread não tinha turno aberto: o prompt abriu um turno.
    Started {
        /// O turno aberto.
        turn: Box<Turn>,
        /// A mensagem `user` do prompt.
        message: Box<Message>,
    },
    /// A thread tinha turno aberto: o prompt entrou na fila.
    Queued(QueuedMessage),
}

impl Submitted {
    /// O turno e a mensagem, se o prompt abriu um turno.
    pub fn turn(self) -> Option<(Turn, Message)> {
        match self {
            Self::Started { turn, message } => Some((*turn, *message)),
            Self::Queued(_) => None,
        }
    }

    /// A mensagem na fila, se o prompt entrou na fila.
    pub fn queued(self) -> Option<QueuedMessage> {
        match self {
            Self::Queued(queued) => Some(queued),
            Self::Started { .. } => None,
        }
    }
}

/// What became of a native subagent's delegated task (L104, L105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeTask {
    /// The task opened the child's first turn.
    Submitted(Submitted),
    /// The child already has a turn, or is not a native subagent: nothing was opened.
    Taken,
    /// The running subagents fill a limit: the child waits for a slot.
    Full,
}

/// Whether an interactive prompt opened or joined a turn or is waiting for a subagent slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativePrompt {
    Submitted(Submitted),
    Deferred(trama_core::QueuedMessage),
}

/// Whether a queued interactive prompt could take a subagent slot.
#[derive(Debug)]
pub enum NativeResume {
    Started(Box<Turn>),
    Full,
    Taken,
}

pub fn has_turns(tx: &Transaction<'_>, thread: ThreadId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM turns WHERE thread_id = ?1)",
        [thread.as_bytes()],
        |row| row.get(0),
    )?)
}

/// The thread's last turn, if it has one.
fn last_turn_id(tx: &Transaction<'_>, thread: ThreadId) -> Result<Option<TurnId>, DbError> {
    tx.query_row(
        "SELECT id FROM turns WHERE thread_id = ?1 ORDER BY turn_index DESC LIMIT 1",
        [thread.as_bytes()],
        |row| row.get::<_, Vec<u8>>(0),
    )
    .optional()?
    .map(|id| TurnId::from_bytes(&id))
    .transpose()
    .map_err(DbError::from)
}

/// Tests whether the queued follow-up still follows the turn observed by this worker, or, with
/// no `previous`, the child still has no turn, as after an edit of its first prompt.
pub fn can_resume_subagent(
    tx: &Transaction<'_>,
    thread: ThreadId,
    (previous, owner): (Option<TurnId>, LeaseOwnerId),
    now: Timestamp,
) -> Result<bool, DbError> {
    Ok(
        crate::subagent_queue::can_admit(tx, thread, owner, now)? == Some(true)
            && open_turn_id(tx, thread)?.is_none()
            && last_turn_id(tx, thread)? == previous,
    )
}

/// The model of the turn the prompts waiting in a native child's queue open: the one their
/// entry asked for, or the model of the child's last turn.
pub fn resume_model(
    tx: &Transaction<'_>,
    thread: ThreadId,
    previous: Option<TurnId>,
) -> Result<Option<ModelRef>, DbError> {
    if let Some(model) = crate::subagent_queue::entry_model(tx, thread)? {
        return Ok(Some(model));
    }
    previous
        .map(|previous| Ok(load_turn(tx, previous)?.model))
        .transpose()
}

fn open_resumed_subagent(
    tx: &Transaction<'_>,
    thread: ThreadId,
    previous: Option<TurnId>,
    (expected, owner, now): (MutationVersion, LeaseOwnerId, Timestamp),
) -> Result<NativeResume, DbError> {
    ensure_accepts_prompt(tx, &load_thread(tx, thread)?)?;
    let model = resume_model(tx, thread, previous)?;
    let cited = crate::turn_environments::queued_environments(tx, thread)?;
    let (queue, report) = take_queue(tx, thread)?;
    crate::subagent_queue::settle_in(tx, thread, !queue.is_empty())?;
    let Some(model) = model.filter(|_| !queue.is_empty()) else {
        return Ok(NativeResume::Taken);
    };
    claim_version(tx, thread, expected, now)?;
    let (turn, _) = open_turn_with(tx, thread, &model, &queue, now)?;
    if report {
        expect_native_report(tx, turn.id)?;
    }
    if let Some(cited) = cited {
        crate::turn_environments::record_queued_in(tx, turn.id, &cited)?;
    }
    write_lease(tx, turn.id, owner, after(now, UNCLAIMED_LEASE))?;
    Ok(NativeResume::Started(Box::new(turn)))
}

impl NativeTask {
    /// What the task submitted, when it opened the child's turn.
    pub fn submitted(self) -> Option<Submitted> {
        match self {
            Self::Submitted(submitted) => Some(submitted),
            Self::Taken | Self::Full => None,
        }
    }
}

/// Abre um turno `pending` na thread, com uma mensagem `user` para cada conteúdo, em ordem.
pub fn open_turn_with(
    tx: &Transaction<'_>,
    thread: ThreadId,
    model: &ModelRef,
    contents: &[Vec<ContentBlock>],
    now: Timestamp,
) -> Result<(Turn, Vec<Message>), DbError> {
    open_turn_with_id(tx, TurnId::new(), thread, model, contents, now)
}

/// Abre o turno com o id reservado pelo envio, para a espera entre processos ser idempotente.
pub fn open_turn_with_id(
    tx: &Transaction<'_>,
    id: TurnId,
    thread: ThreadId,
    model: &ModelRef,
    contents: &[Vec<ContentBlock>],
    now: Timestamp,
) -> Result<(Turn, Vec<Message>), DbError> {
    let runner = local_runner_in(tx, now)?;
    let index: u32 = tx.query_row(
        "SELECT COALESCE(MAX(turn_index) + 1, 0) FROM turns WHERE thread_id = ?1",
        [thread.as_bytes()],
        |row| row.get(0),
    )?;
    tx.execute(
        "INSERT INTO turns (id, thread_id, turn_index, runner_id, provider_id, model_id,
         state, started_at, model_effort) VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'pending', ?7, ?8)",
        params![
            id.as_bytes(),
            thread.as_bytes(),
            index,
            runner.id.as_bytes(),
            model.provider_id,
            model.model_id,
            now.as_millis(),
            model.effort.map(trama_core::Effort::as_str)
        ],
    )?;
    tx.execute(
        "UPDATE threads SET last_prompted_at = MAX(COALESCE(last_prompted_at, ?2), ?2)
         WHERE id = ?1",
        params![thread.as_bytes(), now.as_millis()],
    )?;
    let turn = load_turn(tx, id)?;
    let messages = insert_messages(tx, &turn, Role::User, contents, now)?;
    Ok((turn, messages))
}

/// Abre um turno com as mensagens da fila, em ordem, seguidas do conteúdo novo; a fila esvazia.
pub fn open_turn_after_queue(
    tx: &Transaction<'_>,
    thread: ThreadId,
    model: &ModelRef,
    content: Vec<ContentBlock>,
    now: Timestamp,
) -> Result<(Turn, Vec<Message>), DbError> {
    let (mut contents, report) = take_queue(tx, thread)?;
    contents.push(content);
    let opened = open_turn_with(tx, thread, model, &contents, now)?;
    if report {
        expect_native_report(tx, opened.0.id)?;
    }
    Ok(opened)
}

/// Leva o turno a `next` dentro da transação: confere a transição, sobe a `mutation_version`,
/// grava o estado e, se o turno terminou com mensagens na fila, abre o próximo turno com elas,
/// reservado para o dono do turno que terminou (H08). Numa thread arquivada ou de checkout
/// indisponível, a fila fica guardada.
pub fn advance_in(
    tx: &Transaction<'_>,
    turn: TurnId,
    next: &TurnState,
    usage: Option<TokenUsage>,
    expected: MutationVersion,
    now: Timestamp,
) -> Result<Turn, DbError> {
    let current = load_turn(tx, turn)?;
    let (next, sending_now) = state_after_stop(tx, turn, next)?;
    current.state.check_transition(next)?;
    claim_version(tx, current.thread_id, expected, now)?;
    set_turn_state(tx, turn, next, usage, now)?;
    if matches!(next, TurnState::Completed { .. }) {
        crate::land_results::record(tx, &current, now)?;
    }
    if sending_now {
        crate::send_now::finish(tx, &current, now)?;
    } else if next.is_final() {
        open_queued_turn(tx, &current, now)?;
    }
    load_turn(tx, turn)
}

fn state_after_stop<'a>(
    tx: &Transaction<'_>,
    turn: TurnId,
    next: &'a TurnState,
) -> Result<(&'a TurnState, bool), DbError> {
    if next.is_open() {
        return Ok((next, false));
    }
    let sending_now = crate::send_now::requested(tx, turn)?;
    let cancelled = sending_now || native_stop(tx, turn)?.is_some();
    Ok((
        if cancelled {
            &TurnState::Cancelled
        } else {
            next
        },
        sending_now,
    ))
}

/// D30: numa thread que recusa prompt, a fila fica guardada para o próximo envio. O turno que a
/// fila abre fica com os ambientes que as mensagens dela citavam.
fn open_queued_turn(tx: &Transaction<'_>, ended: &Turn, now: Timestamp) -> Result<(), DbError> {
    if prompt_refusal(tx, &load_thread(tx, ended.thread_id)?)?.is_some() {
        return Ok(());
    }
    if queue_native_follow_up(tx, ended, now)? {
        return Ok(());
    }
    let cited = crate::turn_environments::queued_environments(tx, ended.thread_id)?;
    let (queue, report) = take_queue(tx, ended.thread_id)?;
    if !queue.is_empty() {
        let (opened, _) = open_turn_with(tx, ended.thread_id, &ended.model, &queue, now)?;
        if report {
            expect_native_report(tx, opened.id)?;
        }
        if let Some(cited) = cited {
            crate::turn_environments::record_queued_in(tx, opened.id, &cited)?;
        }
        pass_lease(tx, ended.id, opened.id, now)?;
    }
    Ok(())
}

/// Every turn of a native child waits for a slot (#189): the prompts its ended turn left wait in
/// the queue of the instance instead of opening the next turn. Returns whether the thread is a
/// native child.
fn queue_native_follow_up(
    tx: &Transaction<'_>,
    ended: &Turn,
    now: Timestamp,
) -> Result<bool, DbError> {
    let Some(parent) = crate::children::native_parent(tx, ended.thread_id)? else {
        return Ok(false);
    };
    if crate::queue::has_queue(tx, ended.thread_id)? {
        crate::subagent_queue::queue_resume_in(tx, (ended.thread_id, parent), ended.id, now)?;
    }
    Ok(true)
}

/// The parent of `thread` when a report must wait to wake it: `thread` is a native child with no
/// open turn, and the running children fill a limit or other children wait before it (L113).
fn report_deferral(
    tx: &Transaction<'_>,
    thread: ThreadId,
    limits: Option<(ThreadId, SubagentLimits)>,
    now: Timestamp,
) -> Result<Option<ThreadId>, DbError> {
    let Some((grandparent, limits)) = limits else {
        return Ok(None);
    };
    if open_turn_id(tx, thread)?.is_some() {
        return Ok(None);
    }
    let full = !crate::children::running_subagents(tx, now)?.admits(grandparent, limits)
        || crate::subagent_queue::has_waiting(tx)?;
    Ok(full.then_some(grandparent))
}

/// Claims the report of the child's finished turn for `parent`; `false` when it was delivered.
fn claim_native_report(
    tx: &Transaction<'_>,
    parent: ThreadId,
    child_turn: TurnId,
) -> Result<bool, DbError> {
    Ok(tx.execute(
        "UPDATE turns SET native_report_pending = 0
         WHERE id = ?1 AND native_report_pending = 1 AND finished_at IS NOT NULL
           AND EXISTS (SELECT 1 FROM thread_children
                       WHERE thread_id = turns.thread_id AND parent_thread_id = ?2)",
        params![child_turn.as_bytes(), parent.as_bytes()],
    )? > 0)
}

/// Records that this native subagent turn owes a report to its parent.
pub fn expect_native_report(tx: &Transaction<'_>, turn: TurnId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_report_pending = 1 WHERE id = ?1",
        [turn.as_bytes()],
    )?;
    Ok(())
}

/// Makes the startup error available when the report is delivered after a restart.
pub fn mark_native_start_failed(tx: &Transaction<'_>, turn: TurnId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET native_start_failed = 1 WHERE id = ?1",
        [turn.as_bytes()],
    )?;
    Ok(())
}

fn expect_queued_report(tx: &Transaction<'_>, message: &QueuedMessage) -> Result<(), DbError> {
    tx.execute(
        "UPDATE queued_messages SET native_report_pending = 1 WHERE id = ?1",
        [message.id.as_bytes()],
    )?;
    Ok(())
}

/// Grava o novo estado do turno; um estado final ganha `finished_at`.
pub fn set_turn_state(
    tx: &Transaction<'_>,
    turn: TurnId,
    next: &TurnState,
    usage: Option<TokenUsage>,
    now: Timestamp,
) -> Result<(), DbError> {
    let columns = state_columns(next);
    let finished_at = next.is_final().then_some(now.as_millis());
    let usage = usage.map(|usage| RawUsage {
        input: saturated(usage.input),
        output: saturated(usage.output),
        cache_read: saturated(usage.cache_read),
        cache_write: saturated(usage.cache_write),
        split: usage
            .cache_write_split
            .map(|split| (saturated(split.five_minutes), saturated(split.one_hour))),
    });
    tx.execute(
        "UPDATE turns SET state = ?2, stop_reason = ?3, failure_category = ?4,
         failure_message = ?5, resume_at = ?6, finished_at = ?7,
         input_tokens = COALESCE(?8, input_tokens),
         output_tokens = COALESCE(?9, output_tokens),
         cache_read_tokens = COALESCE(?10, cache_read_tokens),
         cache_write_tokens = COALESCE(?11, cache_write_tokens),
         cache_write_5m_tokens = COALESCE(?12, cache_write_5m_tokens),
         cache_write_1h_tokens = COALESCE(?13, cache_write_1h_tokens)
         WHERE id = ?1",
        params![
            turn.as_bytes(),
            columns.state,
            columns.stop,
            columns.category,
            columns.message,
            columns.resume_at,
            finished_at,
            usage.as_ref().map(|usage| usage.input),
            usage.as_ref().map(|usage| usage.output),
            usage.as_ref().map(|usage| usage.cache_read),
            usage.as_ref().map(|usage| usage.cache_write),
            usage
                .as_ref()
                .and_then(|usage| usage.split)
                .map(|split| split.0),
            usage
                .as_ref()
                .and_then(|usage| usage.split)
                .map(|split| split.1)
        ],
    )?;
    Ok(())
}

impl Db {
    /// O runner local, criado na primeira vez em que é pedido.
    pub fn local_runner(&mut self) -> Result<Runner, DbError> {
        self.write(|tx, clock| local_runner_in(tx, clock.now()))
    }

    /// Um turno pelo id.
    pub fn turn(&self, id: TurnId) -> Result<Turn, DbError> {
        load_turn(&self.conn, id)
    }

    /// O turno aberto da thread (`pending`, `streaming` ou `waiting`), se houver; há no máximo um.
    pub fn open_turn(&self, thread: ThreadId) -> Result<Option<Turn>, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            open_turn_id(tx, thread)?
                .map(|id| load_turn(tx, id))
                .transpose()
        })
    }

    /// Envia um prompt à thread.
    ///
    /// Sem turno aberto, abre um turno `pending` com a mensagem `user`, executado pelo runner
    /// local. Se a fila guardou mensagens (o turno anterior terminou com a thread arquivada ou
    /// com o checkout indisponível), elas entram no turno antes da mensagem, em ordem. Com turno
    /// aberto, o prompt entra no fim da fila da thread e nenhum turno é aberto. Uma thread
    /// arquivada ou de checkout indisponível recusa o prompt.
    pub fn submit_prompt(
        &mut self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        model: ModelRef,
        expected: MutationVersion,
    ) -> Result<Submitted, DbError> {
        self.submit_prompt_with_owner(thread, content, model, expected, None)
    }

    /// Submits a prompt and reserves a newly opened turn for its runtime in the same write.
    pub fn submit_prompt_with_owner(
        &mut self,
        thread: ThreadId,
        content: Vec<ContentBlock>,
        model: ModelRef,
        expected: MutationVersion,
        owner: Option<LeaseOwnerId>,
    ) -> Result<Submitted, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| submit_in(tx, thread, content, &model, expected, owner, clock.now()))
    }

    /// Submits an interactive prompt to a native child within the live limits (L104).
    pub fn submit_subagent_prompt(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        content: Vec<ContentBlock>,
        model: &ModelRef,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        (limits, sender): (SubagentLimits, Option<ThreadId>),
    ) -> Result<NativePrompt, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let input = NativePromptWrite {
                thread,
                content,
                expected,
                report: sender == Some(parent),
                now: clock.now(),
            };
            if let Some(deferred) = input.defer(tx, parent, limits, owner)? {
                return Ok(deferred);
            }
            input.submit(tx, model, owner).map(NativePrompt::Submitted)
        })
    }

    /// Reserves a slot and opens a turn from the child's prompts in a single write.
    pub fn resume_queued_subagent(
        &mut self,
        (thread, parent): (ThreadId, ThreadId),
        previous: Option<TurnId>,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        limits: SubagentLimits,
    ) -> Result<NativeResume, DbError> {
        self.write(|tx, clock| {
            let now = clock.now();
            if !can_resume_subagent(tx, thread, (previous, owner), now)? {
                return Ok(NativeResume::Taken);
            }
            if !crate::children::running_subagents(tx, now)?.admits(parent, limits) {
                return Ok(NativeResume::Full);
            }
            open_resumed_subagent(tx, thread, previous, (expected, owner, now))
        })
    }

    /// Delivers the report of a finished task exactly once. Without a model and owner, it
    /// stays queued for the parent's next turn even when the parent cannot be woken now.
    pub fn submit_native_report(
        &mut self,
        (parent, child_turn): (ThreadId, TurnId),
        content: Vec<ContentBlock>,
        wake: Option<(&ModelRef, LeaseOwnerId)>,
        expected: MutationVersion,
    ) -> Result<Option<Submitted>, DbError> {
        self.submit_native_report_in_limits((parent, child_turn), content, wake, expected, None)
            .map(|report| report.map(|(submitted, _)| submitted))
    }

    /// Delivers a report, deferring a wake when its parent is a subagent without a slot.
    pub fn submit_native_report_in_limits(
        &mut self,
        (parent, child_turn): (ThreadId, TurnId),
        content: Vec<ContentBlock>,
        wake: Option<(&ModelRef, LeaseOwnerId)>,
        expected: MutationVersion,
        limits: Option<(ThreadId, SubagentLimits)>,
    ) -> Result<Option<(Submitted, bool)>, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            if !claim_native_report(tx, parent, child_turn)? {
                return Ok(None);
            }
            let now = clock.now();
            let deferred = report_deferral(tx, parent, limits, now)?;
            let claim = wake.map(|(_, owner)| (owner, after(now, UNCLAIMED_LEASE)));
            let submitted = if let Some((model, owner)) = wake.filter(|_| deferred.is_none()) {
                submit_in(tx, parent, content, model, expected, Some(owner), now)?
            } else {
                claim_version(tx, parent, expected, now)?;
                Submitted::Queued(enqueue(tx, parent, &content, now)?)
            };
            if let Some(grandparent) = deferred {
                crate::subagent_queue::queue_in(tx, (parent, grandparent), None, claim, now)?;
            }
            Ok(Some((submitted, deferred.is_some())))
        })
    }

    /// Opens the delegated turn and marks its report as pending in the same transaction, when
    /// the native subagents running in the instance leave the child a slot within `limits`
    /// (L104): the count and the turn it opens are one write, so two processes cannot both take
    /// the last slot.
    pub fn submit_native_task(
        &mut self,
        child: ThreadId,
        content: Vec<ContentBlock>,
        model: &ModelRef,
        (expected, owner): (MutationVersion, LeaseOwnerId),
        limits: SubagentLimits,
    ) -> Result<NativeTask, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let Some(parent) = crate::children::native_parent(tx, child)? else {
                return Ok(NativeTask::Taken);
            };
            if has_turns(tx, child)? {
                return Ok(NativeTask::Taken);
            }
            let now = clock.now();
            if crate::subagent_queue::can_admit(tx, child, owner, now)? == Some(false)
                || !crate::children::running_subagents(tx, now)?.admits(parent, limits)
            {
                return Ok(NativeTask::Full);
            }
            crate::subagent_queue::take_in(tx, child)?;
            open_native_task(tx, child, content, model, (expected, owner, now))
                .map(NativeTask::Submitted)
        })
    }

    /// Records an unstarted subagent's failure without opening a live slot for it.
    pub fn fail_native_start(
        &mut self,
        child: ThreadId,
        model: &ModelRef,
        reason: &str,
        (report_pending, owner): (bool, LeaseOwnerId),
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        let failed = TurnState::Failed {
            category: trama_core::FailureCategory::Internal,
            message: self.redacted_text(reason),
            resume_at: None,
        };
        self.end_native_start(
            child,
            model,
            &failed,
            (report_pending, Some(owner)),
            expected,
        )
    }

    /// Records that the person or a parent agent stopped a subagent that waited for a slot (#187):
    /// a cancelled turn with no message, whose report the parent waits for.
    pub fn stop_native_start(
        &mut self,
        child: ThreadId,
        model: &ModelRef,
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        self.end_native_start(child, model, &TurnState::Cancelled, (true, None), expected)
    }

    /// Records a final turn for a subagent that did not start.
    fn end_native_start(
        &mut self,
        child: ThreadId,
        model: &ModelRef,
        state: &TurnState,
        (report_pending, owner): (bool, Option<LeaseOwnerId>),
        expected: MutationVersion,
    ) -> Result<Option<TurnId>, DbError> {
        self.write(|tx, clock| {
            if has_turns(tx, child)? {
                return Ok(None);
            }
            let now = clock.now();
            if let Some(owner) = owner
                && crate::subagent_queue::can_admit(tx, child, owner, now)? == Some(false)
            {
                return Ok(None);
            }
            claim_version(tx, child, expected, now)?;
            let (turn, _) = open_turn_with(tx, child, model, &[], now)?;
            record_unstarted_native_outcome(tx, &turn, state, now)?;
            crate::subagent_queue::drop_in(tx, child)?;
            if report_pending {
                expect_native_report(tx, turn.id)?;
            }
            Ok(Some(turn.id))
        })
    }

    /// Leva o turno a outro estado, se a transição for permitida, e grava o uso de tokens.
    ///
    /// Ao chegar a um estado final o turno ganha `finished_at`. Sem `usage`, o uso gravado antes
    /// fica como estava. Se a fila da thread ainda tem mensagens quando o turno termina, elas
    /// abrem juntas o próximo turno, com o mesmo modelo; numa thread arquivada ou de checkout
    /// indisponível, nenhum turno abre e a fila fica guardada para o próximo prompt.
    pub fn advance_turn(
        &mut self,
        turn: TurnId,
        next: TurnState,
        usage: Option<TokenUsage>,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        let next = self.redacted_state(next);
        self.write(|tx, clock| advance_in(tx, turn, &next, usage, expected, clock.now()))
    }

    /// Fecha o turno: grava a mensagem final, o estado final e o uso numa transação só, com uma
    /// `mutation_version`. Se algo for recusado, nem a mensagem nem o estado ficam gravados.
    ///
    /// O estado precisa ser final ([`DbError::NotFinal`]) e a transição, permitida. Como em
    /// [`Db::advance_turn`], sem `usage` o uso gravado fica, e a fila da thread abre o próximo
    /// turno.
    pub fn close_turn(
        &mut self,
        turn: TurnId,
        reply: Option<TurnReply>,
        next: TurnState,
        usage: Option<TokenUsage>,
        expected: MutationVersion,
    ) -> Result<Turn, DbError> {
        if next.is_open() {
            return Err(DbError::NotFinal {
                turn: turn.to_string(),
                state: next.as_str(),
            });
        }
        let reply = reply.map(|reply| self.redacted_reply(reply));
        let next = self.redacted_state(next);
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            if let Some(reply) = reply {
                write_reply(tx, &current, reply, now)?;
            }
            advance_in(tx, turn, &next, usage, expected, now)
        })
    }

    /// Grava uma mensagem no fim de um turno aberto.
    pub fn append_message(
        &mut self,
        turn: TurnId,
        role: Role,
        content: Vec<ContentBlock>,
        expected: MutationVersion,
    ) -> Result<Message, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            claim_version(tx, current.thread_id, expected, now)?;
            let mut messages = insert_messages(tx, &current, role, &[content], now)?;
            messages
                .pop()
                .ok_or_else(|| unknown("messages", "nenhuma mensagem gravada"))
        })
    }

    /// Grava uma mensagem no começo de um turno aberto, antes das que ele já tem, como o contexto
    /// do `SessionStart`, que no Claude Code vem antes do prompt. As outras mensagens do turno
    /// descem uma posição, na mesma ordem.
    pub fn prepend_message(
        &mut self,
        turn: TurnId,
        role: Role,
        content: Vec<ContentBlock>,
        expected: MutationVersion,
    ) -> Result<Message, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let now = clock.now();
            let current = load_open_turn(tx, turn)?;
            claim_version(tx, current.thread_id, expected, now)?;
            // O `seq` é único no turno: as mensagens passam primeiro para depois da última, e
            // depois voltam uma posição abaixo de onde estavam.
            let count: u32 = tx.query_row(
                "SELECT COALESCE(MAX(seq) + 1, 0) FROM messages WHERE turn_id = ?1",
                [turn.as_bytes()],
                |row| row.get(0),
            )?;
            tx.execute(
                "UPDATE messages SET seq = seq + ?2 + 1 WHERE turn_id = ?1",
                params![turn.as_bytes(), count],
            )?;
            tx.execute(
                "UPDATE messages SET seq = seq - ?2 WHERE turn_id = ?1",
                params![turn.as_bytes(), count],
            )?;
            let mut messages = insert_messages(tx, &current, role, &[content], now)?;
            let mut message = messages
                .pop()
                .ok_or_else(|| unknown("messages", "nenhuma mensagem gravada"))?;
            tx.execute(
                "UPDATE messages SET seq = 0 WHERE id = ?1",
                [message.id.as_bytes()],
            )?;
            message.seq = 0;
            Ok(message)
        })
    }

    /// Troca no lugar o conteúdo de uma mensagem de um turno aberto, como o parcial da resposta
    /// que chega em stream (H20). A mensagem fica na mesma posição e com o mesmo instante de
    /// criação.
    pub fn update_message(
        &mut self,
        message: MessageId,
        content: Vec<ContentBlock>,
        expected: MutationVersion,
    ) -> Result<Message, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let current = load_message(tx, message)?;
            load_open_turn(tx, current.turn_id)?;
            claim_version(tx, current.thread_id, expected, clock.now())?;
            replace_content(tx, current, content)
        })
    }

    /// Saves the tool results and new timings in the same mutation of an open turn.
    pub fn record_tool_results(
        &mut self,
        turn: TurnId,
        saved: Option<MessageId>,
        content: Vec<ContentBlock>,
        durations: &[(String, u64)],
        expected: MutationVersion,
    ) -> Result<Message, DbError> {
        let content = self.redacted(content);
        self.write(|tx, clock| {
            let now = clock.now();
            let turn = load_open_turn(tx, turn)?;
            claim_version(tx, turn.thread_id, expected, now)?;
            let message = if let Some(id) = saved {
                let message = load_message(tx, id)?;
                if message.turn_id != turn.id || message.role != Role::User {
                    return Err(unknown("messages", id.to_string()));
                }
                replace_content(tx, message, content)?
            } else {
                insert_messages(tx, &turn, Role::User, &[content], now)?
                    .pop()
                    .ok_or_else(|| unknown("messages", "nenhuma mensagem gravada"))?
            };
            store_tool_durations(tx, turn.id, durations)?;
            Ok(message)
        })
    }

    /// O transcript da thread: os turnos em ordem, cada um com as suas mensagens.
    ///
    /// Uma mensagem gravada numa versão antiga do formato volta na versão atual e é regravada
    /// nela, sem subir a `mutation_version` (D29). Se algum conteúdo não chega à versão atual, a leitura
    /// falha com [`DbError::Content`] e nada é regravado.
    pub fn load_transcript(&self, thread: ThreadId) -> Result<Transcript, DbError> {
        self.transcript_snapshot(thread, |_| Ok(()))
            .map(|(transcript, ())| transcript)
    }

    /// Reads the mentioned conversations in one snapshot. Missing threads are left out.
    pub fn mentioned_conversations(
        &self,
        threads: &[ThreadId],
    ) -> Result<HashMap<ThreadId, MentionedConversation>, DbError> {
        let bytes: Vec<_> = threads.iter().map(ThreadId::as_bytes).collect();
        let values: Vec<&dyn ToSql> = bytes.iter().map(|id| id as &dyn ToSql).collect();
        self.read(|tx| {
            let mut conversations = HashMap::new();
            let titles = crate::batch::select(
                tx,
                "SELECT id, title FROM threads WHERE id IN ({list})",
                &[],
                &values,
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get(1)?)),
            )?;
            for (id, title) in titles {
                conversations.insert(
                    ThreadId::from_bytes(&id)?,
                    MentionedConversation {
                        title,
                        messages: Vec::new(),
                    },
                );
            }
            let messages = crate::batch::select(
                tx,
                &format!(
                    "SELECT {MESSAGE_COLUMNS} FROM messages WHERE thread_id IN ({{list}})
                     ORDER BY thread_id, (SELECT turn_index FROM turns WHERE id = messages.turn_id), seq"
                ),
                &[],
                &values,
                read_message,
            )?;
            for raw in messages {
                let message = raw.into_message()?.value;
                if let Some(conversation) = conversations.get_mut(&message.thread_id) {
                    conversation.messages.push(message);
                }
            }
            Ok(conversations)
        })
    }

    /// Reads the messages of one turn in order, decoding earlier content versions in memory.
    pub fn turn_messages(&self, turn: TurnId) -> Result<Vec<Message>, DbError> {
        let mut statement = self.conn.prepare(&format!(
            "SELECT {MESSAGE_COLUMNS} FROM messages WHERE turn_id = ?1 ORDER BY seq"
        ))?;
        statement
            .query_map([turn.as_bytes()], read_message)?
            .map(|row| Ok(row?.into_message()?.value))
            .collect()
    }

    /// The transcript, last measured conversation request and last manual marker in one snapshot.
    pub fn load_context_snapshot(
        &self,
        thread: ThreadId,
    ) -> Result<
        (
            Transcript,
            Option<usage::MeasuredConversation>,
            Option<CompactionId>,
        ),
        DbError,
    > {
        let (transcript, (request, manual)) = self.transcript_snapshot(thread, |tx| {
            Ok((
                usage::latest_conversation(tx, thread)?,
                compactions::latest_manual(tx, thread)?,
            ))
        })?;
        Ok((transcript, request, manual))
    }

    /// Reads the transcript and queue in the same database snapshot.
    pub fn load_transcript_with_queue(
        &self,
        thread: ThreadId,
    ) -> Result<(Transcript, Vec<QueuedMessage>), DbError> {
        let (transcript, queue) = self.transcript_snapshot(thread, |tx| read_queue(tx, thread))?;
        Ok((transcript, decode_queue(self, queue)?))
    }

    fn transcript_snapshot<T>(
        &self,
        thread: ThreadId,
        extra: impl FnOnce(&Transaction<'_>) -> Result<T, DbError>,
    ) -> Result<(Transcript, T), DbError> {
        let (transcript, evolved, evolved_compactions, extra) = self.read(|tx| {
            let thread = load_thread(tx, thread)?;
            let mut messages: HashMap<TurnId, Vec<Message>> = HashMap::new();
            let mut evolved = Vec::new();
            let mut statement = tx.prepare(&format!(
                "SELECT {MESSAGE_COLUMNS} FROM messages WHERE thread_id = ?1 ORDER BY turn_id, seq"
            ))?;
            for row in statement.query_map([thread.id.as_bytes()], read_message)? {
                let Decoded {
                    value: message,
                    evolved_from,
                } = row?.into_message()?;
                evolved.extend(Evolved::of(
                    message.id.as_bytes(),
                    evolved_from,
                    &message.content,
                ));
                messages.entry(message.turn_id).or_default().push(message);
            }
            let mut compactions = load_compactions(tx, thread.id)?;
            let mut durations = load_tool_durations(tx, thread.id)?;
            let mut summaries = crate::turn_summaries::load_summaries(tx, thread.id)?;
            let mut bookmarks = crate::turn_summaries::load_bookmarks(tx, thread.id)?;
            let mut statement = tx.prepare(&format!(
                "SELECT {TURN_COLUMNS},
                        coalesce((SELECT image_count FROM turn_image_warnings
                                  WHERE turn_id = turns.id), 0)
                 FROM turns
                 WHERE thread_id = ?1 ORDER BY turn_index"
            ))?;
            let turns = statement
                .query_map([thread.id.as_bytes()], |row| {
                    Ok((read_turn(row)?, row.get::<_, usize>(20)?))
                })?
                .map(|row| {
                    let (turn, images_not_sent) = row?;
                    let turn = turn.into_turn()?;
                    let messages = messages.remove(&turn.id).unwrap_or_default();
                    let compactions = compactions.by_turn.remove(&turn.id).unwrap_or_default();
                    let tool_durations = durations.remove(&turn.id).unwrap_or_default();
                    let summary = summaries.remove(&turn.id);
                    let bookmarks = bookmarks.remove(&turn.id).unwrap_or_default();
                    Ok(TurnRecord {
                        turn,
                        messages,
                        compactions,
                        images_not_sent,
                        tool_durations,
                        summary,
                        bookmarks,
                    })
                })
                .collect::<Result<_, DbError>>()?;
            Ok((
                Transcript { thread, turns },
                evolved,
                compactions.evolved,
                extra(tx)?,
            ))
        })?;
        content::rewrite(self, "messages", &evolved)?;
        compactions::rewrite(self, &evolved_compactions)?;
        Ok((transcript, extra))
    }

    /// Records the warning before reporting it to listeners of the turn.
    pub fn record_images_not_sent(&mut self, turn: TurnId, count: usize) -> Result<bool, DbError> {
        self.write(|tx, _| {
            let changed = tx.execute(
                "INSERT INTO turn_image_warnings (turn_id, image_count) VALUES (?1, ?2)
                 ON CONFLICT (turn_id) DO NOTHING",
                params![turn.as_bytes(), count],
            )?;
            Ok(changed != 0)
        })
    }

    /// Records how long the tool call `tool_use_id` of the turn ran, in milliseconds (#137). A
    /// call recorded again keeps the newer time.
    pub fn record_tool_duration(
        &mut self,
        turn: TurnId,
        tool_use_id: &str,
        duration_ms: u64,
    ) -> Result<(), DbError> {
        self.write(|tx, _| store_tool_durations(tx, turn, &[(tool_use_id.to_owned(), duration_ms)]))
    }

    /// Reads the workspace root and last turn's model without loading the transcript.
    pub fn thread_model_context(&self, thread: ThreadId) -> Result<ThreadModelContext, DbError> {
        self.read(|tx| {
            let thread = load_thread(tx, thread)?;
            let workspace_root = crate::repositories::workspace_root(tx, thread.workspace_id)?;
            let latest_model = tx
                .query_row(
                    &format!(
                        "SELECT {TURN_COLUMNS} FROM turns WHERE thread_id = ?1
                         ORDER BY turn_index DESC LIMIT 1"
                    ),
                    [thread.id.as_bytes()],
                    RawModel::read,
                )
                .optional()?
                .map(RawModel::into_model)
                .transpose()?;
            Ok(ThreadModelContext {
                checkout: thread.checkout_id,
                workspace_root,
                latest_model,
            })
        })
    }

    /// O status da thread, derivado do último turno.
    pub fn thread_status(&self, thread: ThreadId) -> Result<ThreadStatus, DbError> {
        self.read(|tx| {
            load_thread(tx, thread)?;
            let last = tx
                .query_row(
                    &format!(
                        "SELECT {TURN_COLUMNS} FROM turns WHERE thread_id = ?1
                         ORDER BY turn_index DESC LIMIT 1"
                    ),
                    [thread.as_bytes()],
                    read_turn,
                )
                .optional()?
                .map(RawTurn::into_turn)
                .transpose()?;
            Ok(ThreadStatus::derive(last.as_ref().map(|turn| &turn.state)))
        })
    }
}

/// Keeps how long each tool call of the turn ran, in one statement per block of rows.
fn store_tool_durations(
    tx: &Transaction<'_>,
    turn: TurnId,
    durations: &[(String, u64)],
) -> Result<(), DbError> {
    let turn = turn.as_bytes();
    let values: Vec<(&str, i64)> = durations
        .iter()
        .map(|(call, duration)| (call.as_str(), i64::try_from(*duration).unwrap_or(i64::MAX)))
        .collect();
    let rows: Vec<[&dyn ToSql; 3]> = values
        .iter()
        .map(|(call, duration)| [&turn as &dyn ToSql, call, duration])
        .collect();
    crate::batch::insert(
        tx,
        "tool_durations",
        ["turn_id", "tool_use_id", "duration_ms"],
        "ON CONFLICT (turn_id, tool_use_id) DO UPDATE SET duration_ms = excluded.duration_ms",
        &rows,
    )
}

/// How long each tool call of the thread's turns ran, by turn and `tool_use_id`.
fn load_tool_durations(
    tx: &Transaction<'_>,
    thread: ThreadId,
) -> Result<HashMap<TurnId, BTreeMap<String, u64>>, DbError> {
    let mut statement = tx.prepare(
        "SELECT tool_durations.turn_id, tool_use_id, duration_ms
         FROM tool_durations JOIN turns ON turns.id = tool_durations.turn_id
         WHERE turns.thread_id = ?1",
    )?;
    let mut durations: HashMap<TurnId, BTreeMap<String, u64>> = HashMap::new();
    for row in statement.query_map([thread.as_bytes()], |row| {
        Ok((
            row.get::<_, Vec<u8>>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
        ))
    })? {
        let (turn, call, duration) = row?;
        durations
            .entry(TurnId::from_bytes(&turn)?)
            .or_default()
            .insert(call, u64::try_from(duration).unwrap_or_default());
    }
    Ok(durations)
}
