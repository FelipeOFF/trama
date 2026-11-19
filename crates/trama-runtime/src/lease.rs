//! A reserva do turno em execução (H10): o runtime reserva no banco cada turno que executa, com o
//! dono dele e um prazo, e renova a reserva enquanto o turno anda. Se o processo morre, a reserva
//! vence, e quem encontra o turno aberto o encerra (`Db::close_expired_turn`).
//!
//! Vale para os dois tipos de turno, o de provider e o do Claude Agent: quem executa um turno
//! passa a operação a [`run`], que reserva antes da primeira escrita e renova até fechar o turno.
//! Quando outro processo encerra o turno porque a reserva venceu, como depois de este processo
//! ficar parado além do prazo, a renovação cancela a operação. Uma falha, inclusive ao reservar
//! ou iniciar o turno, devolve o desfecho já gravado se o turno terminou.

use std::future::Future;
use std::time::Duration;

use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use trama_core::{LeaseOwnerId, TurnId};
use trama_db::DbError;
use trama_llm::CancellationToken;

use crate::bridge::Bridge;
use crate::options::LeaseTiming;
use crate::runtime::Inner;
use crate::{RuntimeError, TurnOutcome};

/// A reserva de um turno, renovada enquanto o valor vive.
#[derive(Debug)]
pub struct Lease {
    renewal: JoinHandle<()>,
}

/// Executa com a reserva viva e reconcilia falhas com o estado final persistido. Um erro num
/// turno ainda aberto continua sendo erro, inclusive quando outro runtime possui a reserva.
pub async fn run(
    inner: &Inner,
    turn: TurnId,
    stop: CancellationToken,
    operation: impl Future<Output = Result<TurnOutcome, RuntimeError>>,
) -> Result<TurnOutcome, RuntimeError> {
    let result = match Lease::hold(inner, turn, stop).await {
        Ok(_lease) => operation.await,
        Err(error) => Err(error),
    };
    if result.is_err()
        && let Ok(turn) = inner.db.run(move |db| db.turn(turn)).await
        && !turn.state.is_open()
    {
        return Ok(TurnOutcome { turn });
    }
    result
}

impl Lease {
    /// Reserva o turno para este runtime e começa a renová-la. Se a reserva se perder, `stop` é
    /// cancelado. Um turno reservado por outro processo é recusado com `DbError::TurnLeased`.
    pub async fn hold(
        inner: &Inner,
        turn: TurnId,
        stop: CancellationToken,
    ) -> Result<Self, RuntimeError> {
        let (owner, timing) = (inner.owner, inner.lease);
        let cancelled = inner
            .db
            .run(move |db| {
                db.claim_turn(turn, owner, timing.ttl)?;
                db.turn_cancel_requested(turn)
            })
            .await?;
        if cancelled {
            stop.cancel();
        }
        let renewal = tokio::spawn(renew(inner.db.clone(), (turn, owner), timing, stop));
        Ok(Self { renewal })
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.renewal.abort();
    }
}

/// Renova a reserva a cada intervalo até ela se perder. Uma renovação que falha por outro motivo,
/// como o banco ocupado por outro processo, tenta de novo no intervalo seguinte.
/// O enviar agora é consultado à parte, sem esperar nem antecipar o prazo de renovação.
async fn renew(
    db: Bridge,
    (turn, owner): (TurnId, LeaseOwnerId),
    timing: LeaseTiming,
    stop: CancellationToken,
) {
    let mut every = tokio::time::interval(timing.renew_every);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    every.reset();
    let mut checks = tokio::time::interval(Duration::from_millis(100).min(timing.renew_every));
    checks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    checks.reset();
    loop {
        tokio::select! {
            _ = checks.tick(), if !stop.is_cancelled() => {
                if matches!(db.run(move |db| db.turn_cancel_requested(turn)).await, Ok(true)) {
                    stop.cancel();
                }
            }
            _ = every.tick() => {
                match db.run(move |db| db.renew_turn_lease(turn, owner, timing.ttl)).await {
                    Err(RuntimeError::Db(DbError::LeaseLost { .. })) => {
                        stop.cancel();
                        return;
                    }
                    Err(RuntimeError::Stopped) => return,
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "lease_tests.rs"]
mod tests;
