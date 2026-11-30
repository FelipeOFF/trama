//! Enviar agora entre processos: o executor encerra o turno com o parcial e as saídas de
//! cancelamento antes de o substituto poder começar. O pedido e a transferência são persistidos.

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    ContentBlock, LeaseOwnerId, ModelRef, MutationVersion, ThreadId, Timestamp, Turn, TurnId,
    TurnState,
};

use crate::content;
use crate::leases::{UNCLAIMED_LEASE, after, lease_of, write_lease};
use crate::queue::{enqueue, take_queue};
use crate::stored::parse;
use crate::threads::{claim_version, load_thread};
use crate::turns::{advance_in, ensure_accepts_prompt, load_turn, open_turn_id, open_turn_with_id};
use crate::{Db, DbError};

/// Um envio identificado antes da espera pelo cancelamento. Repetir o mesmo pedido é idempotente.
#[derive(Debug, Clone)]
pub struct SendNowRequest {
    pub turn: TurnId,
    pub owner: LeaseOwnerId,
    pub model: ModelRef,
    pub content: Vec<ContentBlock>,
}

pub fn requested(tx: &Transaction<'_>, turn: TurnId) -> Result<bool, DbError> {
    Ok(tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM send_now_requests WHERE turn_id = ?1)",
        [turn.as_bytes()],
        |row| row.get(0),
    )?)
}

fn load_request(tx: &Transaction<'_>, turn: TurnId) -> Result<SendNowRequest, DbError> {
    let (id, owner, provider, model, effort, json, version): (
        Vec<u8>,
        Vec<u8>,
        String,
        String,
        Option<String>,
        String,
        u32,
    ) = tx.query_row(
        "SELECT next_turn_id, owner, provider_id, model_id, model_effort, content_json,
         content_version FROM send_now_requests WHERE turn_id = ?1",
        [turn.as_bytes()],
        |row| {
            Ok((
                row.get(0)?,
                row.get(1)?,
                row.get(2)?,
                row.get(3)?,
                row.get(4)?,
                row.get(5)?,
                row.get(6)?,
            ))
        },
    )?;
    Ok(SendNowRequest {
        turn: TurnId::from_bytes(&id)?,
        owner: LeaseOwnerId::from_bytes(&owner)?,
        model: ModelRef {
            provider_id: provider,
            model_id: model,
            effort: effort
                .as_deref()
                .map(|value| parse("send_now_requests.model_effort", value))
                .transpose()?,
        },
        content: content::decode(version, &json)?.value,
    })
}

fn save_request(
    tx: &Transaction<'_>,
    turn: TurnId,
    request: &SendNowRequest,
) -> Result<(), DbError> {
    let (version, json) = content::encode(&request.content)?;
    tx.execute(
        "INSERT INTO send_now_requests
         (turn_id, next_turn_id, owner, provider_id, model_id, model_effort, content_json, content_version)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![turn.as_bytes(), request.turn.as_bytes(), request.owner.as_bytes(),
                request.model.provider_id, request.model.model_id,
                request.model.effort.map(trama_core::Effort::as_str), json, version],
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
    let (mut contents, report) = take_queue(tx, thread)?;
    contents.push(request.content.clone());
    let (turn, _) = open_turn_with_id(tx, request.turn, thread, &request.model, &contents, now)?;
    if report {
        crate::turns::expect_native_report(tx, turn.id)?;
    }
    write_lease(tx, turn.id, request.owner, after(now, UNCLAIMED_LEASE))?;
    Ok(turn)
}

/// Completa a transferência dentro da transação que fecha o turno. D30 mantém o prompt na fila
/// se a thread passou a recusar novos turnos durante o cancelamento.
pub fn finish(tx: &Transaction<'_>, ended: &Turn, now: Timestamp) -> Result<(), DbError> {
    let request = load_request(tx, ended.id)?;
    let thread = load_thread(tx, ended.thread_id)?;
    match ensure_accepts_prompt(tx, &thread) {
        Ok(()) => {
            open_requested(tx, thread.id, &request, now)?;
        }
        Err(DbError::ThreadArchived { .. } | DbError::CheckoutUnavailable { .. }) => {
            enqueue(tx, thread.id, &request.content, now)?;
        }
        Err(error) => return Err(error),
    }
    Ok(())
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
        self.request_send_now_in_limits(thread, request, expected, None)
    }

    /// Requests a handoff, enforcing the limits if this native child needs a new slot.
    pub fn request_send_now_in_limits(
        &mut self,
        thread: ThreadId,
        request: &SendNowRequest,
        expected: MutationVersion,
        limits: Option<crate::SubagentLimits>,
    ) -> Result<Option<Turn>, DbError> {
        let request = &SendNowRequest {
            turn: request.turn,
            owner: request.owner,
            model: request.model.clone(),
            content: self.redacted(request.content.clone()),
        };
        self.write(|tx, clock| {
            if let Some(turn) = find_turn(tx, request.turn)? {
                return Ok(Some(turn));
            }
            let current = load_thread(tx, thread)?;
            ensure_accepts_prompt(tx, &current)?;
            if let Some(ended) = deferred_request(tx, request.turn)? {
                return Err(DbError::TurnClosed {
                    turn: ended.to_string(),
                });
            }
            let now = clock.now();
            let Some(open) = open_turn_id(tx, thread)? else {
                crate::children::require_subagent_slot(tx, thread, limits, now)?;
                claim_version(tx, thread, expected, now)?;
                return open_requested(tx, thread, request, now).map(Some);
            };
            if limits.is_some() && !occupies_slot(tx, open, now)? {
                crate::children::require_subagent_slot(tx, thread, limits, now)?;
            }
            cancel_for_request(tx, (thread, open), request, expected, now)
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
}

fn occupies_slot(tx: &Transaction<'_>, turn: TurnId, now: Timestamp) -> Result<bool, DbError> {
    let expiry = match lease_of(tx, turn)? {
        Some(lease) => lease.expires_at,
        None => after(load_turn(tx, turn)?.started_at, UNCLAIMED_LEASE),
    };
    Ok(now <= expiry)
}

/// Reserva o cancelamento para o primeiro pedido, ou conclui o de um executor sem reserva viva.
fn cancel_for_request(
    tx: &Transaction<'_>,
    (thread, open): (ThreadId, TurnId),
    request: &SendNowRequest,
    expected: MutationVersion,
    now: Timestamp,
) -> Result<Option<Turn>, DbError> {
    let pending = requested(tx, open)?;
    if !pending {
        save_request(tx, open, request)?;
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
         WHERE r.next_turn_id = ?1 AND t.state IN ('completed', 'cancelled', 'failed')",
            [next.as_bytes()],
            |row| row.get(0),
        )
        .optional()?;
    Ok(ended.map(|id| TurnId::from_bytes(&id)).transpose()?)
}
