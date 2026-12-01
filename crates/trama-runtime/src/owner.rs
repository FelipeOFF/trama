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
use crate::runtime::{Inner, Runtime};
use crate::{
    RuntimeError, TurnCancellation, TurnEvent, TurnOutcome, acp_turn, provider_turn, transcript,
};

/// O que os turnos precisam para começar, ou a falha com que eles terminam. Os turnos que a fila
/// abre usam o modelo do turno anterior, então servem os mesmos.
#[derive(Debug, Clone)]
pub enum Prepared {
    Provider(Box<Result<TurnModel, Failure>>, TurnSettings),
    Agent(Result<Agent, trama_acp::Failure>),
}

impl Prepared {
    /// O que o turno que a fila abre usa (H53): o mesmo, salvo o agente declarado cuja declaração
    /// mudou nas settings, que sobe de novo. O turno de provider relê as settings em cada rodada.
    async fn reload(self, inner: &Inner, turn: &Turn) -> Result<Self, RuntimeError> {
        let Self::Agent(agent) = self else {
            return Ok(self);
        };
        let thread = turn.thread_id;
        let (root, checkout) = inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                let root = db.workspace_root(record.workspace_id)?;
                Ok((root, db.checkout(record.checkout_id)?.root))
            })
            .await?;
        let settings = inner.live_settings(root.as_deref())?;
        let provider = &turn.model.provider_id;
        Ok(Self::Agent(
            inner
                .agents
                .reload(provider, agent, (&settings, &checkout))
                .await,
        ))
    }
}

/// Executa o turno e os que a fila abre depois dele, e devolve o desfecho do último. Cada turno
/// tem o seu cancelamento: cancelar um não cancela o que a fila abre no fim dele. Antes de cada
/// turno, avisa as versões de arquivos de settings que não valem (H53).
pub async fn run(
    runtime: Runtime,
    turn: Turn,
    prepared: Prepared,
    cancel: TurnCancellation,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let ended = runtime.clone();
    let mut current = (turn.thread_id, turn.id);
    let first = turn.id;
    let outcome = turns(runtime, turn, prepared, cancel, events, &mut current).await;
    ended.inner.native_started.finish(current.0);
    ended.inner.native_started.finish_wake(first);
    // The last turn ends here, with its outcome or with the error that stopped it.
    crate::instance_events::turn_ended(&ended.inner, current.0, current.1).await;
    if let Ok(outcome) = &outcome {
        ended.summarize_turn(&outcome.turn);
    }
    ended.inner.woken.finish(current.0, first);
    let wake = outcome
        .as_ref()
        .is_ok_and(|outcome| outcome.turn.state != trama_core::TurnState::Cancelled);
    ended.inner.terminals.turn_finished(current.0, first, wake);
    // The prompts a native child's turn left wait for a slot in the queue, which this runtime
    // claims (#189).
    ended.drive_subagents();
    outcome
}

/// The loop of [`run`]: `current` follows the turn that runs, for the channel of the instance.
async fn turns(
    runtime: Runtime,
    mut turn: Turn,
    mut prepared: Prepared,
    cancel: TurnCancellation,
    events: mpsc::UnboundedSender<TurnEvent>,
    current: &mut (trama_core::ThreadId, trama_core::TurnId),
) -> Result<TurnOutcome, RuntimeError> {
    let inner = Arc::clone(&runtime.inner);
    let mut stop = cancel.current();
    loop {
        let thread = turn.thread_id;
        *current = (thread, turn.id);
        crate::instance_events::turn_started(&inner, thread, turn.id);
        let checkout = inner
            .db
            .run(move |db| Ok(db.thread(thread)?.checkout_id))
            .await?;
        let redactions = crate::runtime::refresh_redaction(&inner, checkout).await?;
        for rejected in inner.live.take_rejected() {
            let _ = events.send(rejected.into());
        }
        let outcome = crate::redaction::CURRENT
            .scope(
                redactions,
                Box::pin(async {
                    Ok::<_, RuntimeError>(match &prepared {
                        Prepared::Provider(model, settings) => {
                            let model = model.as_ref().clone();
                            let environments = runtime.turn_environments(&turn).await?;
                            Box::pin(provider_turn::run(
                                Arc::clone(&inner),
                                turn,
                                model,
                                provider_turn::TurnStart {
                                    settings: settings.clone(),
                                    environments,
                                    runtime: Some(runtime.downgrade()),
                                },
                                stop,
                                events.clone(),
                            ))
                            .await?
                        }
                        Prepared::Agent(agent) => {
                            let thread = turn.thread_id;
                            let outcome = acp_turn::run(
                                runtime.clone(),
                                turn,
                                agent.clone(),
                                stop,
                                events.clone(),
                            )
                            .await?;
                            transcript::sync(&inner, thread).await;
                            outcome
                        }
                    })
                }),
            )
            .await?;
        crate::subagents::turn_ended(&runtime, &outcome.turn).await;
        let Some(next) = queued_turn(&inner, &outcome.turn).await? else {
            return Ok(outcome);
        };
        turn = next.turn.clone();
        prepared = prepared.reload(&inner, &turn).await?;
        crate::instance_events::turn_ended(&inner, outcome.turn.thread_id, outcome.turn.id).await;
        runtime.summarize_turn(&outcome.turn);
        stop = cancel.renew(turn.id);
        let _ = events.send(TurnEvent::NextTurn {
            ended: outcome.turn,
            next: Box::new(next),
        });
    }
}

/// O sucessor de `ended` aberto pela fila e reservado para este runtime.
async fn queued_turn(inner: &Inner, ended: &Turn) -> Result<Option<TurnRecord>, RuntimeError> {
    let (thread, id, owner) = (ended.thread_id, ended.id, inner.owner);
    inner
        .db
        .run(move |db| {
            let Some(open) = db.queued_turn_after(id, owner)? else {
                return Ok(None);
            };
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
/// Devolve `true` quando entregou mensagens ao turno.
pub async fn read_queue(
    inner: &Inner,
    turn: &Turn,
    events: &mpsc::UnboundedSender<TurnEvent>,
) -> Result<bool, RuntimeError> {
    let (thread, id) = (turn.thread_id, turn.id);
    let messages = inner
        .db
        .write(thread, move |db, version| db.deliver_queue(id, version))
        .await?;
    let delivered = !messages.is_empty();
    if delivered {
        let _ = events.send(TurnEvent::QueueRead { messages });
    }
    Ok(delivered)
}
