//! A reserva dos turnos (H10): quem executa um turno o reserva por um prazo e renova a reserva
//! enquanto o turno anda. Um turno aberto com a reserva vencida ficou sem dono, como o de um
//! processo que morreu, e quem o encontra o encerra `failed`, com o parcial que já estava gravado.
//!
//! A reserva não muda o conteúdo da thread, então reservar e renovar não sobem a
//! `mutation_version`; encerrar o turno sobe.

use std::time::Duration;

use rusqlite::{OptionalExtension, Transaction, params};
use trama_core::{
    FailureCategory, LeaseOwnerId, ThreadId, Timestamp, Turn, TurnId, TurnLease, TurnState,
};

use crate::threads::load_thread;
use crate::turns::{advance_in, load_open_turn, load_turn, open_turn_id};
use crate::{Db, DbError};

/// Por quanto tempo um turno que ninguém reservou conta como reservado desde que abriu: o tempo de
/// o processo que o abriu reservá-lo.
pub const UNCLAIMED_LEASE: Duration = Duration::from_secs(30);

/// A mensagem do turno encerrado porque a reserva venceu.
pub const INTERRUPTED: &str = "interrompido: o processo que executava o turno parou antes do fim";

/// O instante `ttl` depois de `at`, sem passar do maior instante.
pub fn after(at: Timestamp, ttl: Duration) -> Timestamp {
    let millis = i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX);
    Timestamp::from_millis(at.as_millis().saturating_add(millis))
}

/// A reserva gravada no turno, se há uma.
pub fn lease_of(tx: &Transaction<'_>, turn: TurnId) -> Result<Option<TurnLease>, DbError> {
    let row: Option<(Option<Vec<u8>>, Option<i64>)> = tx
        .query_row(
            "SELECT lease_owner, lease_expires_at FROM turns WHERE id = ?1",
            [turn.as_bytes()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let Some((owner, expires_at)) = row else {
        return Err(DbError::NotFound {
            entity: "turno",
            id: turn.to_string(),
        });
    };
    let (Some(owner), Some(expires_at)) = (owner, expires_at) else {
        return Ok(None);
    };
    Ok(Some(TurnLease {
        owner: LeaseOwnerId::from_bytes(&owner)?,
        expires_at: Timestamp::from_millis(expires_at),
    }))
}

pub fn write_lease(
    tx: &Transaction<'_>,
    turn: TurnId,
    owner: LeaseOwnerId,
    expires_at: Timestamp,
) -> Result<TurnLease, DbError> {
    tx.execute(
        "UPDATE turns SET lease_owner = ?2, lease_expires_at = ?3 WHERE id = ?1",
        params![turn.as_bytes(), owner.as_bytes(), expires_at.as_millis()],
    )?;
    Ok(TurnLease { owner, expires_at })
}

fn clear_lease(tx: &Transaction<'_>, turn: TurnId) -> Result<(), DbError> {
    tx.execute(
        "UPDATE turns SET lease_owner = NULL, lease_expires_at = NULL WHERE id = ?1",
        [turn.as_bytes()],
    )?;
    Ok(())
}

/// Reserva `next` para o dono de `ended`, se `ended` tinha um, pelo tempo que um turno aberto
/// conta como reservado: o dono do turno que terminou executa o turno que a fila abriu no fim
/// dele (H08) e o reserva de novo quando começa.
pub fn pass_lease(
    tx: &Transaction<'_>,
    ended: TurnId,
    next: TurnId,
    now: Timestamp,
) -> Result<(), DbError> {
    tx.execute(
        "INSERT INTO queue_successors (ended_turn_id, next_turn_id) VALUES (?1, ?2)",
        params![ended.as_bytes(), next.as_bytes()],
    )?;
    if let Some(lease) = lease_of(tx, ended)? {
        write_lease(tx, next, lease.owner, after(now, UNCLAIMED_LEASE))?;
    }
    Ok(())
}

impl Db {
    /// O sucessor que a fila abriu ao encerrar `ended`, se continua aberto e reservado para
    /// `owner`. Um turno de outro envio nunca é adotado só por ter o mesmo dono.
    pub fn queued_turn_after(
        &self,
        ended: TurnId,
        owner: LeaseOwnerId,
    ) -> Result<Option<Turn>, DbError> {
        self.read(|tx| {
            let next: Option<Vec<u8>> = tx
                .query_row(
                    "SELECT t.id FROM queue_successors q JOIN turns t ON t.id = q.next_turn_id
                     WHERE q.ended_turn_id = ?1 AND t.lease_owner = ?2
                     AND t.state IN ('pending', 'streaming', 'waiting')",
                    params![ended.as_bytes(), owner.as_bytes()],
                    |row| row.get(0),
                )
                .optional()?;
            next.map(|id| load_turn(tx, TurnId::from_bytes(&id)?))
                .transpose()
        })
    }

    /// Quantos turnos da instância estão em `streaming` com a reserva viva, em qualquer processo:
    /// os que gastam a máquina agora (K29 do grill do M5b). Um turno em `waiting` ou com a reserva
    /// vencida fica de fora.
    pub fn streaming_turns(&self) -> Result<u32, DbError> {
        let now = self.now().as_millis();
        self.read(|tx| {
            let count: u32 = tx.query_row(
                "SELECT COUNT(*) FROM turns
                 WHERE state = 'streaming' AND lease_expires_at > ?1",
                [now],
                |row| row.get(0),
            )?;
            Ok(count)
        })
    }

    /// Reserva o turno aberto para `owner` por `ttl`, a partir de agora. Quem já é o dono reserva
    /// de novo; um turno reservado por outro dono é recusado com [`DbError::TurnLeased`], mesmo
    /// com a reserva vencida, que só [`Db::close_expired_turn`] desfaz.
    pub fn claim_turn(
        &mut self,
        turn: TurnId,
        owner: LeaseOwnerId,
        ttl: Duration,
    ) -> Result<TurnLease, DbError> {
        self.write(|tx, clock| {
            load_open_turn(tx, turn)?;
            if let Some(lease) = lease_of(tx, turn)?
                && lease.owner != owner
            {
                return Err(DbError::TurnLeased {
                    turn: turn.to_string(),
                    owner: lease.owner.to_string(),
                });
            }
            write_lease(tx, turn, owner, after(clock.now(), ttl))
        })
    }

    /// Estende a reserva do dono por `ttl`, a partir de agora, mesmo que ela tenha vencido sem
    /// ninguém encerrar o turno. Um turno que terminou, ou que não é reservado por `owner`, recusa
    /// com [`DbError::LeaseLost`].
    pub fn renew_turn_lease(
        &mut self,
        turn: TurnId,
        owner: LeaseOwnerId,
        ttl: Duration,
    ) -> Result<TurnLease, DbError> {
        self.write(|tx, clock| {
            let open = load_turn(tx, turn)?.state.is_open();
            let owned = lease_of(tx, turn)?.is_some_and(|lease| lease.owner == owner);
            if !(open && owned) {
                return Err(DbError::LeaseLost {
                    turn: turn.to_string(),
                });
            }
            write_lease(tx, turn, owner, after(clock.now(), ttl))
        })
    }

    /// A reserva do turno, se alguém o reservou.
    pub fn turn_lease(&self, turn: TurnId) -> Result<Option<TurnLease>, DbError> {
        self.read(|tx| lease_of(tx, turn))
    }

    /// Encerra o turno aberto da thread se a reserva dele venceu: o turno vai a `failed`
    /// (`internal`, [`INTERRUPTED`]) com as mensagens que já estavam gravadas, e a fila da thread
    /// abre o próximo turno, como em qualquer fim de turno, sem reserva. Devolve o turno encerrado.
    ///
    /// A reserva vence depois do prazo; um turno que ninguém reservou vence
    /// [`UNCLAIMED_LEASE`] depois de abrir. Com um enviar agora pendente, o turno termina
    /// `cancelled`, e o substituto fica reservado para quem pediu o envio.
    pub fn close_expired_turn(&mut self, thread: ThreadId) -> Result<Option<Turn>, DbError> {
        self.write(|tx, clock| close_expired(tx, thread, None, clock.now()))
    }

    /// Como [`Db::close_expired_turn`], e o turno que a fila abre fica reservado para `owner` por
    /// [`UNCLAIMED_LEASE`], na mesma transação: quem encerra o turno de um processo que parou
    /// executa a fila dele (H08). A reserva de um enviar agora pendente continua com quem o pediu.
    pub fn close_expired_turn_for(
        &mut self,
        thread: ThreadId,
        owner: LeaseOwnerId,
    ) -> Result<Option<Turn>, DbError> {
        self.write(|tx, clock| close_expired(tx, thread, Some(owner), clock.now()))
    }
}

/// Encerra o turno aberto da thread se a reserva dele venceu, e reserva para `heir` o turno que a
/// fila abre, ou o deixa sem reserva. O dono do turno vencido parou: o turno da fila não fica com
/// ele.
fn close_expired(
    tx: &Transaction<'_>,
    thread: ThreadId,
    heir: Option<LeaseOwnerId>,
    now: Timestamp,
) -> Result<Option<Turn>, DbError> {
    let version = load_thread(tx, thread)?.mutation_version;
    let Some(id) = open_turn_id(tx, thread)? else {
        return Ok(None);
    };
    let deadline = match lease_of(tx, id)? {
        Some(lease) => lease.expires_at,
        None => after(load_turn(tx, id)?.started_at, UNCLAIMED_LEASE),
    };
    if now <= deadline {
        return Ok(None);
    }
    let interrupted = TurnState::Failed {
        category: FailureCategory::Internal,
        message: INTERRUPTED.to_owned(),
        resume_at: None,
    };
    let closed = advance_in(tx, id, &interrupted, None, version, now)?;
    recover_successor(tx, &closed, heir, now)?;
    Ok(Some(closed))
}

fn recover_successor(
    tx: &Transaction<'_>,
    closed: &Turn,
    heir: Option<LeaseOwnerId>,
    now: Timestamp,
) -> Result<(), DbError> {
    // A recuperação cria outra cadeia de execução, mesmo quando ocorre no mesmo runtime.
    tx.execute(
        "DELETE FROM queue_successors WHERE ended_turn_id = ?1",
        [closed.id.as_bytes()],
    )?;
    if crate::send_now::requested(tx, closed.id)? {
        return Ok(());
    }
    if let Some(next) = open_turn_id(tx, closed.thread_id)? {
        match heir {
            Some(owner) => {
                write_lease(tx, next, owner, after(now, UNCLAIMED_LEASE))?;
            }
            None => clear_lease(tx, next)?,
        }
    }
    Ok(())
}
