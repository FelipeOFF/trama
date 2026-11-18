//! A reserva do turno em execução (H10): o runtime reserva no banco cada turno que executa, com o
//! dono dele e um prazo, e renova a reserva enquanto o turno anda. Se o processo morre, a reserva
//! vence, e quem encontra o turno aberto o encerra (`Db::close_expired_turn`).
//!
//! Vale para os dois tipos de turno, o de provider e o do Claude Agent: quem executa um turno
//! chama [`Lease::hold`] antes da primeira escrita nele e guarda o valor até fechar o turno.
//! Quando outro processo encerra o turno porque a reserva venceu, como depois de este processo
//! ficar parado além do prazo, a renovação falha, o token dado a [`Lease::hold`] é cancelado e
//! [`Lease::is_lost`] passa a valer: o turno para e devolve o que ficou gravado.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;
use trama_core::{LeaseOwnerId, TurnId};
use trama_db::DbError;
use trama_llm::CancellationToken;

use crate::RuntimeError;
use crate::bridge::Bridge;
use crate::options::LeaseTiming;
use crate::runtime::Inner;

/// A reserva de um turno, renovada enquanto o valor vive.
#[derive(Debug)]
pub struct Lease {
    renewal: JoinHandle<()>,
    lost: Arc<AtomicBool>,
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
        inner
            .db
            .run(move |db| db.claim_turn(turn, owner, timing.ttl))
            .await?;
        let lost = Arc::new(AtomicBool::new(false));
        let renewal = tokio::spawn(renew(
            inner.db.clone(),
            (turn, owner),
            timing,
            Arc::clone(&lost),
            stop,
        ));
        Ok(Self { renewal, lost })
    }

    /// Se outro processo encerrou o turno e a reserva se perdeu.
    pub fn is_lost(&self) -> bool {
        self.lost.load(Ordering::SeqCst)
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.renewal.abort();
    }
}

/// Renova a reserva a cada intervalo até ela se perder. Uma renovação que falha por outro motivo,
/// como o banco ocupado por outro processo, tenta de novo no intervalo seguinte.
async fn renew(
    db: Bridge,
    (turn, owner): (TurnId, LeaseOwnerId),
    timing: LeaseTiming,
    lost: Arc<AtomicBool>,
    stop: CancellationToken,
) {
    let mut every = tokio::time::interval(timing.renew_every);
    every.set_missed_tick_behavior(MissedTickBehavior::Delay);
    every.reset();
    loop {
        every.tick().await;
        match db
            .run(move |db| db.renew_turn_lease(turn, owner, timing.ttl))
            .await
        {
            Err(RuntimeError::Db(DbError::LeaseLost { .. })) => {
                lost.store(true, Ordering::SeqCst);
                stop.cancel();
                return;
            }
            Err(RuntimeError::Stopped) => return,
            _ => {}
        }
    }
}
