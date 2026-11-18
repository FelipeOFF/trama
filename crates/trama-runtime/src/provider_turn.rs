//! O turno de provider em rodadas (H04, H28): cada rodada manda um request montado do transcript
//! gravado e roda as tools que o modelo pede; o turno termina quando o modelo para sem pedir
//! tool, e o fim do último stream fecha o turno.

use std::sync::Arc;

use tokio::sync::mpsc;
use trama_core::{TokenUsage, Turn, TurnState};
use trama_db::TurnReply;
use trama_llm::{CancellationToken, Failure, Outcome, Request};

use crate::compaction::{Compactor, View};
use crate::model::TurnModel;
use crate::round::{self, Round, RoundEnd, TurnContext};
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
    let model = match model {
        Ok(model) => model,
        Err(failure) => {
            let state = round::final_state(Outcome::Failed(failure));
            return close(&inner, &turn, None, state, None).await;
        }
    };
    let (thread, id) = (turn.thread_id, turn.id);
    let root = inner
        .db
        .write(thread, move |db, version| {
            db.advance_turn(id, TurnState::Streaming, None, version)?;
            Ok(db.thread_scope(thread)?.root)
        })
        .await?;
    let system = system_prompt::for_turn(&inner, &turn).await?;
    let context = TurnContext {
        tools: Arc::clone(&inner.tools),
        inner,
        turn,
        cancel,
        events,
        root,
    };
    let compactor = Compactor::for_turn(&context.turn, &model);
    let mut usage = None;
    let mut retry_attempts = 0;
    loop {
        let transcript = context
            .inner
            .db
            .run(move |db| db.load_transcript(thread))
            .await?;
        let build = |view| request(&context, &model, view, &system);
        let Some(prepared) = compactor
            .prepare(&context, &model, transcript, build)
            .await?
        else {
            return close(
                &context.inner,
                &context.turn,
                None,
                TurnState::Cancelled,
                usage,
            )
            .await;
        };
        usage = added(usage, prepared.usage);
        let mut request = prepared.request;
        request.retry_attempts = retry_attempts;
        let mut round = Round::new(&context);
        let end = round
            .run(model.provider.stream(request, context.cancel.clone()))
            .await;
        usage = added(usage, round.usage());
        let end = end?;
        Compactor::finish_round(&context, round.take_compacted(), prepared.through, &end).await?;
        let (reply, state) = match end {
            RoundEnd::Tools => {
                retry_attempts = 0;
                continue;
            }
            RoundEnd::Retry { attempt, wait } => {
                retry_attempts = attempt;
                tokio::select! {
                    () = tokio::time::sleep(wait) => continue,
                    () = context.cancel.cancelled() => (None, TurnState::Cancelled),
                }
            }
            RoundEnd::Close { state, reply } => (reply, state),
        };
        return close(&context.inner, &context.turn, reply, state, usage).await;
    }
}

/// O request da rodada, montado da thread como o último marcador a deixa, com o prompt de sistema
/// e as tools do turno.
fn request(context: &TurnContext, model: &TurnModel, view: View, system: &str) -> Request {
    let turn = &context.turn;
    let mut request = Request::new(
        &turn.model.model_id,
        view.messages,
        model.max_output_tokens(),
    );
    request.compacted = view.native;
    request.thinking = model.thinking();
    request.system = Some(system.to_owned());
    request.thread = Some(turn.thread_id);
    request.tools = context.tools.definitions();
    request
}

/// Fecha o turno: a resposta final, o estado e o uso de todas as rodadas numa transação só.
async fn close(
    inner: &Inner,
    turn: &Turn,
    reply: Option<TurnReply>,
    state: TurnState,
    usage: Option<TokenUsage>,
) -> Result<TurnOutcome, RuntimeError> {
    let id = turn.id;
    let closed = inner
        .db
        .write(turn.thread_id, move |db, version| {
            db.close_turn(id, reply.clone(), state.clone(), usage, version)
        })
        .await?;
    Ok(TurnOutcome { turn: closed })
}

/// A soma do uso de duas rodadas, campo a campo.
const fn added(a: Option<TokenUsage>, b: Option<TokenUsage>) -> Option<TokenUsage> {
    match (a, b) {
        (Some(a), Some(b)) => Some(TokenUsage {
            input: a.input.saturating_add(b.input),
            output: a.output.saturating_add(b.output),
            cache_read: a.cache_read.saturating_add(b.cache_read),
            cache_write: a.cache_write.saturating_add(b.cache_write),
        }),
        (Some(usage), None) | (None, Some(usage)) => Some(usage),
        (None, None) => None,
    }
}
