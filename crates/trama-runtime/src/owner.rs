//! O dono dos turnos de uma thread (H08, D15): o runtime que executa um turno executa também o
//! turno que a fila abre no fim dele, e assim por diante, até a thread ficar sem turno aberto.
//!
//! O turno lê a fila no começo e entre rodadas (H21); o turno do agente externo só no começo,
//! porque o agente roda o turno inteiro.
//!
//! O banco reserva o turno que a fila abre para o dono do turno que terminou, na mesma transação
//! em que o fecha. É por essa reserva que o runtime acha o turno seguinte: um turno aberto por
//! outro processo, como o de um enviar agora, fica com quem o abriu.

use std::sync::Arc;

use tokio::sync::mpsc;
use trama_acp::Agent;
use trama_core::Turn;
use trama_db::TurnRecord;
use trama_llm::Failure;

use crate::model::TurnModel;
use crate::provider_turn::TurnSettings;
use crate::runtime::Inner;
use crate::turn::Cancel;
use crate::{RuntimeError, TurnEvent, TurnOutcome, acp_turn, provider_turn};

/// O que os turnos precisam para começar, ou a falha com que eles terminam. Os turnos que a fila
/// abre usam o modelo do turno anterior, então servem os mesmos.
#[derive(Debug, Clone)]
pub enum Prepared {
    Provider(Result<TurnModel, Failure>, TurnSettings),
    Agent(Result<Agent, trama_acp::Failure>),
}

/// Executa o turno e os que a fila abre depois dele, e devolve o desfecho do último. Cada turno
/// tem o seu cancelamento: cancelar um não cancela o que a fila abre no fim dele.
pub async fn run(
    inner: Arc<Inner>,
    mut turn: Turn,
    prepared: Prepared,
    cancel: Cancel,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let mut stop = cancel.current();
    loop {
        let outcome = match &prepared {
            Prepared::Provider(model, settings) => {
                let model = model.clone();
                provider_turn::run(
                    Arc::clone(&inner),
                    turn,
                    model,
                    *settings,
                    stop,
                    events.clone(),
                )
                .await?
            }
            Prepared::Agent(agent) => {
                acp_turn::run(
                    Arc::clone(&inner),
                    turn,
                    agent.clone(),
                    stop,
                    events.clone(),
                )
                .await?
            }
        };
        let Some(next) = queued_turn(&inner, &outcome.turn).await? else {
            return Ok(outcome);
        };
        turn = next.turn.clone();
        stop = cancel.renew();
        let _ = events.send(TurnEvent::NextTurn {
            ended: outcome.turn,
            next,
        });
    }
}

/// O turno que a fila abriu no fim de `ended`, se ele é deste runtime: o turno aberto da thread,
/// reservado para ele, com as mensagens da fila.
async fn queued_turn(inner: &Inner, ended: &Turn) -> Result<Option<TurnRecord>, RuntimeError> {
    let (thread, owner) = (ended.thread_id, inner.owner);
    inner
        .db
        .run(move |db| {
            let Some(open) = db.open_turn(thread)? else {
                return Ok(None);
            };
            if db
                .turn_lease(open.id)?
                .is_none_or(|lease| lease.owner != owner)
            {
                return Ok(None);
            }
            let transcript = db.load_transcript(thread)?;
            Ok(transcript
                .turns
                .into_iter()
                .find(|record| record.turn.id == open.id))
        })
        .await
}

/// Lê a fila da thread no turno aberto, no começo dele e entre rodadas (H21): cada mensagem da
/// fila vira uma mensagem `user` do turno, e o modelo a recebe no request seguinte.
pub async fn read_queue(
    inner: &Inner,
    turn: &Turn,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<(), RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    let messages = inner
        .db
        .write(thread, move |db, version| db.deliver_queue(id, version))
        .await?;
    if !messages.is_empty() {
        let _ = events.send(TurnEvent::QueueRead { messages });
    }
    Ok(())
}
