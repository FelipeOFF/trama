//! O turno de provider: o request montado do transcript gravado, a resposta em stream repassada
//! em eventos e gravada aos lotes, e o fechamento do turno com o fim do stream.

use std::sync::Arc;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use trama_core::{ContentBlock, FailureCategory, MessageId, Role, Turn, TurnId, TurnState};
use trama_db::{Transcript, TurnReply};
use trama_llm::{
    CancellationToken, EventStream, Failure, Outcome, Request, StreamEnd, StreamEvent,
};

use crate::bridge::Bridge;
use crate::draft::Draft;
use crate::model::TurnModel;
use crate::runtime::Inner;
use crate::system_prompt;
use crate::{RuntimeError, TurnEvent, TurnHandle, TurnOutcome};

/// Começa a executar o turno numa task própria. Sem o modelo pronto, como quando o catálogo do
/// provider falhou, o turno termina com a falha.
pub fn spawn(inner: Arc<Inner>, turn: Turn, model: Result<TurnModel, Failure>) -> TurnHandle {
    let (events, receiver) = mpsc::unbounded_channel();
    let cancel = CancellationToken::new();
    let (thread, id) = (turn.thread_id, turn.id);
    let task = tokio::spawn(run(inner, turn, model, cancel.clone(), events));
    TurnHandle::new(thread, id, receiver, cancel, task)
}

async fn run(
    inner: Arc<Inner>,
    turn: Turn,
    model: Result<TurnModel, Failure>,
    cancel: CancellationToken,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<TurnOutcome, RuntimeError> {
    let mut recorder = Recorder::new(inner.db.clone(), &turn);
    let model = match model {
        Ok(model) => model,
        Err(failure) => {
            let closed = recorder.close(failed_end(failure)).await?;
            return Ok(TurnOutcome { turn: closed });
        }
    };
    let (thread, id) = (turn.thread_id, turn.id);
    let transcript = inner
        .db
        .write(thread, move |db, version| {
            db.advance_turn(id, TurnState::Streaming, None, version)?;
            db.load_transcript(thread)
        })
        .await?;
    let system = system_prompt::for_turn(&inner, &turn).await?;
    let stream = model
        .provider
        .stream(request(&turn, &model, transcript, system), cancel);
    let end = follow(stream, &mut recorder, &events, &inner).await?;
    let closed = recorder.close(end).await?;
    Ok(TurnOutcome { turn: closed })
}

/// O request da rodada, montado do transcript gravado, com o prompt de sistema do turno.
fn request(turn: &Turn, model: &TurnModel, transcript: Transcript, system: String) -> Request {
    let messages = transcript
        .turns
        .into_iter()
        .flat_map(|record| record.messages)
        .collect();
    let mut request = Request::new(&turn.model.model_id, messages, model.max_output_tokens());
    request.thinking = model.thinking();
    request.system = Some(system);
    request.thread = Some(turn.thread_id);
    request
}

/// Lê o stream até o fim: repassa cada pedaço em eventos e grava o parcial a cada intervalo e no
/// fim de cada bloco.
async fn follow(
    mut stream: EventStream,
    recorder: &mut Recorder,
    events: &mpsc::UnboundedSender<TurnEvent>,
    inner: &Inner,
) -> Result<StreamEnd, RuntimeError> {
    let mut batch = tokio::time::interval(inner.flush_interval);
    batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
    batch.reset();
    loop {
        tokio::select! {
            event = stream.next() => match event {
                Some(StreamEvent::End(end)) => return Ok(end),
                Some(event) => {
                    if let Some(event) = recorder.apply(&event) {
                        // Quem consome pode ter parado de ler; o turno segue.
                        let _ = events.send(event);
                    }
                    if recorder.closed_block {
                        recorder.flush().await?;
                    }
                }
                None => return Ok(lost_end()),
            },
            _ = batch.tick() => recorder.flush().await?,
        }
    }
}

/// O fim de um stream que acabou sem o fim, como o de uma task do provider que caiu.
fn lost_end() -> StreamEnd {
    failed_end(Failure::new(
        FailureCategory::Internal,
        None,
        "o stream parou sem o fim",
    ))
}

/// O fim de um turno que falhou sem resposta.
const fn failed_end(failure: Failure) -> StreamEnd {
    StreamEnd {
        outcome: Outcome::Failed(failure),
        content: Vec::new(),
        usage: None,
    }
}

/// O estado final do turno para o fim do stream.
fn final_state(outcome: Outcome) -> TurnState {
    match outcome {
        Outcome::Completed { stop } => TurnState::Completed { stop },
        Outcome::Cancelled => TurnState::Cancelled,
        Outcome::Failed(failure) => TurnState::Failed {
            category: failure.category,
            message: failure.api_error(),
            resume_at: failure.resume_at,
        },
    }
}

/// Grava a resposta do turno enquanto ela chega: o parcial numa mensagem do assistente, criada no
/// primeiro pedaço e atualizada no lugar depois.
struct Recorder {
    db: Bridge,
    thread: trama_core::ThreadId,
    turn: TurnId,
    draft: Draft,
    /// A mensagem do parcial, depois da primeira gravação.
    saved: Option<MessageId>,
    /// Se o último evento fechou um bloco.
    closed_block: bool,
}

impl Recorder {
    fn new(db: Bridge, turn: &Turn) -> Self {
        Self {
            db,
            thread: turn.thread_id,
            turn: turn.id,
            draft: Draft::default(),
            saved: None,
            closed_block: false,
        }
    }

    /// Junta o evento do stream ao parcial e devolve o evento do turno que ele vira.
    fn apply(&mut self, event: &StreamEvent) -> Option<TurnEvent> {
        self.closed_block = self.draft.apply(event);
        match event {
            StreamEvent::Text { index, text } => Some(TurnEvent::Text {
                index: *index,
                text: text.clone(),
            }),
            StreamEvent::Thinking { index, text } => Some(TurnEvent::Thinking {
                index: *index,
                text: text.clone(),
            }),
            StreamEvent::Retrying {
                attempt,
                wait,
                failure,
            } => {
                self.draft.discard();
                Some(TurnEvent::Retrying {
                    attempt: *attempt,
                    wait: *wait,
                    category: failure.category,
                    message: failure.message.clone(),
                })
            }
            _ => None,
        }
    }

    /// Grava o parcial, se ele mudou desde a última gravação.
    async fn flush(&mut self) -> Result<(), RuntimeError> {
        let Some(content) = self.draft.take_changes() else {
            return Ok(());
        };
        match self.saved {
            Some(message) => {
                self.db
                    .write(self.thread, move |db, version| {
                        db.update_message(message, content.clone(), version)
                    })
                    .await?;
            }
            None if content.is_empty() => {}
            None => {
                let turn = self.turn;
                let message = self
                    .db
                    .write(self.thread, move |db, version| {
                        db.append_message(turn, Role::Assistant, content.clone(), version)
                    })
                    .await?;
                self.saved = Some(message.id);
            }
        }
        Ok(())
    }

    /// Fecha o turno com o fim do stream: a resposta final, o estado e o uso numa transação só.
    async fn close(self, end: StreamEnd) -> Result<Turn, RuntimeError> {
        let reply = reply(self.saved, end.content);
        let state = final_state(end.outcome);
        let (turn, usage) = (self.turn, end.usage);
        self.db
            .write(self.thread, move |db, version| {
                db.close_turn(turn, Some(reply.clone()), state.clone(), usage, version)
            })
            .await
    }
}

/// A resposta final: no lugar do parcial gravado, ou numa mensagem nova.
const fn reply(saved: Option<MessageId>, content: Vec<ContentBlock>) -> TurnReply {
    match saved {
        Some(message) => TurnReply::Replace { message, content },
        None => TurnReply::Append(content),
    }
}
