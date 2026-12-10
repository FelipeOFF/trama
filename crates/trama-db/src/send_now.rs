//! Enviar agora entre processos: o executor encerra o turno com o parcial e as saídas de
//! cancelamento antes de o substituto poder começar. O pedido e a transferência são persistidos.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    ContentBlock, LeaseOwnerId, ModelRef, MutationVersion, QueuedId, QueuedMessage, ThreadId,
    Timestamp, Turn, TurnId, TurnState,
};

use crate::content;
use crate::leases::{UNCLAIMED_LEASE, after, lease_of, write_lease};
use crate::native_subagents::has_native_edit;
use crate::queue::{enqueue, take_queue};
use crate::stored::{parse, unknown};
use crate::subagent_queue::{Entry, queue_entry_in};
use crate::threads::{claim_version, load_thread};
use crate::turns::{advance_in, ensure_accepts_prompt, load_turn, open_turn_id, open_turn_with_id};
use crate::{Db, DbError, InvokedSkill, SubagentLimits, TurnEnvironments};

/// What became of a "Send now".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SendNow {
    /// The replacement turn opened.
    Started(Box<Turn>),
    /// The replacement waits for a slot of the native subagents' limits (L119, L122), with the
    /// message it left in the child's queue.
    Queued(QueuedMessage),
}

/// Um envio identificado antes da espera pelo cancelamento. Repetir o mesmo pedido é idempotente.
#[derive(Debug, Clone)]
pub struct SendNowRequest {
    pub turn: TurnId,
    pub owner: LeaseOwnerId,
    pub model: ModelRef,
    pub content: Vec<ContentBlock>,
    pub environments: Option<TurnEnvironments>,
    pub skill: Option<InvokedSkill>,
}

pub fn requested(tx: &Transaction<'_>, turn: TurnId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM send_now_requests WHERE turn_id = ?1)",
        [turn.as_bytes()],
        |row| row.get(0),
    )?)
}

struct StoredRequest {
    turn: Vec<u8>,
    owner: Vec<u8>,
    provider: String,
    model: String,
    effort: Option<String>,
    content: String,
    version: u32,
    environments: Option<String>,
    skill: Option<String>,
}

fn load_request(tx: &Transaction<'_>, turn: TurnId) -> Result<SendNowRequest, DbError> {
    let stored = tx.query_row(
        "SELECT next_turn_id, owner, provider_id, model_id, model_effort, content_json,
         content_version, prompt_environments, prompt_skill FROM send_now_requests WHERE turn_id = ?1",
        [turn.as_bytes()],
        |row| {
            Ok(StoredRequest {
                turn: row.get(0)?,
                owner: row.get(1)?,
                provider: row.get(2)?,
                model: row.get(3)?,
                effort: row.get(4)?,
                content: row.get(5)?,
                version: row.get(6)?,
                environments: row.get(7)?,
                skill: row.get(8)?,
            })
        },
    )?;
    Ok(SendNowRequest {
        turn: TurnId::from_bytes(&stored.turn)?,
        owner: LeaseOwnerId::from_bytes(&stored.owner)?,
        model: ModelRef {
            provider_id: stored.provider,
            model_id: stored.model,
            effort: stored
                .effort
                .as_deref()
                .map(|value| parse("send_now_requests.model_effort", value))
                .transpose()?,
        },
        content: content::decode(stored.version, &stored.content)?.value,
        environments: stored
            .environments
            .as_deref()
            .map(|value| {
                serde_json::from_str(value)
                    .map_err(|error| unknown("send_now_requests.prompt_environments", error))
            })
            .transpose()?,
        skill: stored
            .skill
            .as_deref()
            .map(|value| {
                serde_json::from_str(value)
                    .map_err(|error| unknown("send_now_requests.prompt_skill", error))
            })
            .transpose()?,
    })
}

fn save_request(
    tx: &Transaction<'_>,
    turn: TurnId,
    request: &SendNowRequest,
) -> Result<(), DbError> {
    let (version, json) = content::encode(&request.content)?;
    let environments = request
        .environments
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| unknown("send_now_requests.prompt_environments", error))?;
    let skill = request
        .skill
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| unknown("send_now_requests.prompt_skill", error))?;
    tx.execute(
        "INSERT INTO send_now_requests
         (turn_id, next_turn_id, owner, provider_id, model_id, model_effort, content_json, content_version, prompt_environments, prompt_skill)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
        params![turn.as_bytes(), request.turn.as_bytes(), request.owner.as_bytes(),
                request.model.provider_id, request.model.model_id,
                request.model.effort.map(trama_core::Effort::as_str), json, version, environments, skill],
    )?;
    Ok(())
}

fn find_turn(tx: &Transaction<'_>, id: TurnId) -> Result<Option<Turn>, DbError> {
    match load_turn(tx, id) {
        Ok(turn) => Ok(Some(turn)),
        Err(DbError::NotFound { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn open_requested(
    tx: &Transaction<'_>,
    thread: ThreadId,
    request: &SendNowRequest,
    now: Timestamp,
) -> Result<Turn, DbError> {
    let cited = crate::turn_environments::queued_environments(tx, thread)?;
    let crate::queue::QueueContents {
        mut contents,
        report,
        mut skills,
    } = take_queue(tx, thread)?;
    contents.push(request.content.clone());
    skills.extend(request.skill.clone());
    let (turn, _) = open_turn_with_id(tx, request.turn, thread, &request.model, &contents, now)?;
    crate::skill_invocations::record_invocations(tx, &turn, &skills, now)?;
    let environments = request
        .environments
        .as_ref()
        .filter(|record| !record.environments.is_empty())
        .or(cited.as_ref())
        .or(request.environments.as_ref());
    crate::turn_environments::record_queued_in(tx, turn.id, environments)?;
    if report {
        crate::native_subagents::expect_native_report(tx, turn.id)?;
    }
    write_lease(tx, turn.id, request.owner, after(now, UNCLAIMED_LEASE))?;
    Ok(turn)
}

/// Completa a transferência dentro da transação que fecha o turno. D30 mantém o prompt na fila
/// se a thread passou a recusar novos turnos durante o cancelamento.
///
/// In a native child whose turn lost its reservation, the replacement does not take the slot
/// the turn held, which its process gave up: it waits for the admission, in front of the queue
/// (L119), claimed by whoever asked for it.
pub fn finish(tx: &Transaction<'_>, ended: &Turn, now: Timestamp) -> Result<(), DbError> {
    let request = load_request(tx, ended.id)?;
    let thread = load_thread(tx, ended.thread_id)?;
    match ensure_accepts_prompt(tx, &thread) {
        Ok(()) => {
            let parent = crate::children::native_parent(tx, thread.id)?;
            if let Some(parent) = parent
                && !occupies_slot(tx, ended.id, now)?
            {
                let entry = Entry {
                    model: Some(&request.model),
                    front: true,
                    ..Entry::default()
                };
                let queued = wait_for_slot(tx, (thread.id, parent), &request, entry, now)?;
                tx.execute(
                    "UPDATE send_now_requests SET queued_id = ?2 WHERE turn_id = ?1",
                    params![ended.id.as_bytes(), queued.id.as_bytes()],
                )?;
                return Ok(());
            }
            open_requested(tx, thread.id, &request, now)?;
        }
        Err(DbError::ThreadArchived { .. } | DbError::CheckoutUnavailable { .. }) => {
            enqueue_request(tx, thread.id, &request, now)?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
}

/// Leaves the requested content in the child's queue and the child in the queue of the
/// instance, claimed by whoever asked for it, as `entry` says.
fn wait_for_slot(
    tx: &Transaction<'_>,
    (thread, parent): (ThreadId, ThreadId),
    request: &SendNowRequest,
    entry: Entry<'_>,
    now: Timestamp,
) -> Result<QueuedMessage, DbError> {
    let queued = enqueue_request(tx, thread, request, now)?;
    if crate::turns::has_turns(tx, thread)? || has_native_edit(tx, thread)? {
        let claim = Some((request.owner, after(now, UNCLAIMED_LEASE)));
        queue_entry_in(tx, (thread, parent), entry, claim, now)?;
    }
    Ok(queued)
}

fn enqueue_request(
    tx: &Transaction<'_>,
    thread: ThreadId,
    request: &SendNowRequest,
    now: Timestamp,
) -> Result<QueuedMessage, DbError> {
    let queued = enqueue(tx, thread, &request.content, now)?;
    crate::queue::record_prompt_metadata(
        tx,
        queued.id,
        (request.environments.as_ref(), request.skill.as_ref()),
    )?;
    Ok(queued)
}

/// The message a "Send now" left queued for a slot, if it did; once its turn opened, the message
/// is gone from the queue, and what is given back is its content.
fn queued_request(
    tx: &Transaction<'_>,
    thread: ThreadId,
    request: &SendNowRequest,
) -> Result<Option<QueuedMessage>, DbError> {
    let found: Option<(Vec<u8>, i64)> = tx
        .query_row(
            "SELECT r.queued_id, t.finished_at FROM send_now_requests r
             JOIN turns t ON t.id = r.turn_id
             WHERE r.next_turn_id = ?1 AND t.thread_id = ?2 AND r.queued_id IS NOT NULL
             UNION ALL
             SELECT queued_id, queued_at FROM subagent_queued_sends WHERE id = ?1 AND thread_id = ?2",
            params![request.turn.as_bytes(), thread.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((id, ended)) = found else {
        return Ok(None);
    };
    let id = QueuedId::from_bytes(&id)?;
    let waiting = crate::queue::queued_by_id(tx, id)?;
    Ok(Some(waiting.unwrap_or_else(|| QueuedMessage {
        id,
        thread_id: thread,
        seq: 0,
        content: request.content.clone(),
        created_at: Timestamp::from_millis(ended),
    })))
}

/// Leaves the request waiting for a slot when it would open a native child's turn that the
/// limits have no room for, or that would go before the children waiting (L122), as the first
/// task still waiting does. Returns the message it queued.
fn defer_for_slot(
    tx: &Transaction<'_>,
    (thread, request): (ThreadId, &SendNowRequest),
    limits: Option<SubagentLimits>,
    (expected, now): (MutationVersion, Timestamp),
) -> Result<Option<QueuedMessage>, DbError> {
    let Some(limits) = limits else {
        return Ok(None);
    };
    let Some(parent) = crate::children::native_parent(tx, thread)? else {
        return Ok(None);
    };
    let room = (crate::turns::has_turns(tx, thread)? || has_native_edit(tx, thread)?)
        && crate::subagent_queue::slot_free(tx, parent, limits, now)?;
    if room {
        return Ok(None);
    }
    claim_version(tx, thread, expected, now)?;
    let entry = Entry {
        model: Some(&request.model),
        ..Entry::default()
    };
    let queued = wait_for_slot(tx, (thread, parent), request, entry, now)?;
    tx.execute(
        "INSERT INTO subagent_queued_sends (id, thread_id, queued_id, queued_at) VALUES (?1, ?2, ?3, ?4)",
        params![request.turn.as_bytes(), thread.as_bytes(), queued.id.as_bytes(), now.as_millis()],
    )?;
    Ok(Some(queued))
}

impl Db {
    /// Pede o cancelamento cooperativo e abre o substituto depois do fechamento pelo executor.
    /// `None` pede uma nova consulta com o mesmo `request`; outro enviar agora em andamento é
    /// atendido primeiro. Uma reserva vencida permite concluir a transferência com o parcial salvo.
    pub fn request_send_now(
        &mut self,
        thread: ThreadId,
        request: &SendNowRequest,
        expected: MutationVersion,
    ) -> Result<Option<Turn>, DbError> {
        Ok(self
            .request_send_now_in_limits(thread, request, expected, None)?
            .and_then(|sent| match sent {
                SendNow::Started(turn) => Some(*turn),
                SendNow::Queued(_) => None,
            }))
    }

    /// Requests a handoff in a thread that may be a native child: its replacement turn waits in
    /// the queue for a slot of `limits` when it would need one that is not free (L119, L122).
    pub fn request_send_now_in_limits(
        &mut self,
        thread: ThreadId,
        request: &SendNowRequest,
        expected: MutationVersion,
        limits: Option<SubagentLimits>,
    ) -> Result<Option<SendNow>, DbError> {
        self.request_send_now_with_drafts(thread, request, expected, limits, (None, None))
    }

    /// Consumes pending comments when the replacement request first becomes durable.
    /// A model asked for takes the thread off Default in that same write (L189).
    pub fn request_send_now_with_drafts(
        &mut self,
        thread: ThreadId,
        request: &SendNowRequest,
        expected: MutationVersion,
        limits: Option<SubagentLimits>,
        options: (Option<&crate::PendingDelivery>, Option<&crate::ModelChoice>),
    ) -> Result<Option<SendNow>, DbError> {
        let (delivery, choice) = options;
        let delivery = delivery.map(|delivery| self.redact_delivery(delivery));
        let request = &SendNowRequest {
            turn: request.turn,
            owner: request.owner,
            model: request.model.clone(),
            content: self.redacted(request.content.clone()),
            environments: request.environments.clone(),
            skill: request.skill.clone(),
        };
        self.write(|tx, clock| {
            let ready = |tx: &Transaction<'_>| -> Result<Option<SendNow>, DbError> {
                if let Some(turn) = find_turn(tx, request.turn)? {
                    return Ok(Some(SendNow::Started(Box::new(turn))));
                }
                Ok(queued_request(tx, thread, request)?.map(SendNow::Queued))
            };
            if let Some(sent) = ready(tx)? {
                return Ok(Some(sent));
            }
            let current = load_thread(tx, thread)?;
            ensure_accepts_prompt(tx, &current)?;
            if let Some(ended) = deferred_request(tx, request.turn)? {
                return Err(DbError::TurnClosed {
                    turn: ended.to_string(),
                });
            }
            let now = clock.now();
            if let Some(open) = open_turn_id(tx, thread)? {
                cancel_for_request(
                    tx,
                    (thread, open),
                    request,
                    expected,
                    now,
                    (delivery.as_ref(), choice),
                )?;
                ready(tx)
            } else {
                if let Some(choice) = choice {
                    choice.apply(tx, thread)?;
                }
                start_request(
                    tx,
                    (thread, request),
                    (expected, now),
                    limits,
                    delivery.as_ref(),
                )
                .map(Some)
            }
        })
    }

    /// Whether the turn has a cooperative cancellation request from any runtime.
    pub fn turn_cancel_requested(&self, turn: TurnId) -> Result<bool, DbError> {
        self.read(|tx| {
            Ok(tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM send_now_requests WHERE turn_id = ?1)
                  OR EXISTS (SELECT 1 FROM turns WHERE id = ?1 AND native_stop_by_agent IS NOT NULL)",
                [turn.as_bytes()],
                |row| row.get(0),
            )?)
        })
    }

    /// The expired native turn a queued replacement cancelled, while it still owes a report.
    pub fn report_for_queued_send(&self, request: TurnId) -> Result<Option<TurnId>, DbError> {
        self.read(|tx| {
            let id: Option<Vec<u8>> = tx.query_row(
                "SELECT t.id FROM send_now_requests r JOIN turns t ON t.id = r.turn_id
                 WHERE r.next_turn_id = ?1 AND r.queued_id IS NOT NULL AND t.native_report_pending = 1
                   AND t.finished_at IS NOT NULL",
                [request.as_bytes()], |row| row.get(0),
            ).optional()?;
            Ok(id.as_deref().map(TurnId::from_bytes).transpose()?)
        })
    }
}

fn occupies_slot(tx: &Transaction<'_>, turn: TurnId, now: Timestamp) -> Result<bool, DbError> {
    let expiry = match lease_of(tx, turn)? {
        Some(lease) => lease.expires_at,
        None => after(load_turn(tx, turn)?.started_at, UNCLAIMED_LEASE),
    };
    Ok(now <= expiry)
}

fn start_request(
    tx: &Transaction<'_>,
    (thread, request): (ThreadId, &SendNowRequest),
    (expected, now): (MutationVersion, Timestamp),
    limits: Option<SubagentLimits>,
    delivery: Option<&crate::PendingDelivery>,
) -> Result<SendNow, DbError> {
    if let Some(delivery) = delivery {
        delivery.consume(tx)?;
    }
    if let Some(queued) = defer_for_slot(tx, (thread, request), limits, (expected, now))? {
        return Ok(SendNow::Queued(queued));
    }
    claim_version(tx, thread, expected, now)?;
    open_requested(tx, thread, request, now).map(|turn| SendNow::Started(Box::new(turn)))
}

/// Reserva o cancelamento para o primeiro pedido, ou conclui o de um executor sem reserva viva.
fn cancel_for_request(
    tx: &Transaction<'_>,
    (thread, open): (ThreadId, TurnId),
    request: &SendNowRequest,
    expected: MutationVersion,
    now: Timestamp,
    options: (Option<&crate::PendingDelivery>, Option<&crate::ModelChoice>),
) -> Result<Option<Turn>, DbError> {
    let (delivery, choice) = options;
    let pending = requested(tx, open)?;
    if !pending {
        if let Some(delivery) = delivery {
            delivery.consume(tx)?;
        }
        save_request(tx, open, request)?;
        if let Some(choice) = choice {
            choice.apply(tx, thread)?;
        }
    }
    if lease_of(tx, open)?.is_none_or(|lease| now > lease.expires_at) {
        advance_in(tx, open, &TurnState::Cancelled, None, expected, now)?;
    } else if !pending {
        claim_version(tx, thread, expected, now)?;
    }
    find_turn(tx, request.turn)
}

/// Um pedido já encerrado sem abrir substituto ficou na fila por D30; não pode ser reenviado.
fn deferred_request(tx: &Transaction<'_>, next: TurnId) -> Result<Option<TurnId>, DbError> {
    let ended: Option<Vec<u8>> = tx
        .query_row(
            "SELECT t.id FROM send_now_requests r JOIN turns t ON t.id = r.turn_id
         WHERE r.next_turn_id = ?1 AND r.queued_id IS NULL
           AND t.state IN ('completed', 'cancelled', 'failed')",
            [next.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(ended.map(|id| TurnId::from_bytes(&id)).transpose()?)
}
