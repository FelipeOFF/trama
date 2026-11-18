//! A reserva do turno pela API do runtime (H10): o turno em execução fica reservado para o
//! runtime, que renova a reserva enquanto ele anda; o turno que um processo morto deixou aberto é
//! encerrado por quem o encontra, inclusive por quem manda um prompt à thread, e o turno que outro
//! processo encerrou para de andar.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, PATIENCE, Reply, START, TestServer, finish, next, text_blocks};
use serde_json::json;
use trama_core::{
    ContentBlock, FailureCategory, FixedClock, LeaseOwnerId, Role, StopReason, ThreadId, Timestamp,
    TurnId, TurnLease, TurnState,
};
use trama_db::{Db, INTERRUPTED, TurnRecord};
use trama_runtime::{Prompt, RuntimeError, TurnEvent};

const TTL: Duration = Duration::from_secs(30);

fn interrupted() -> TurnState {
    TurnState::Failed {
        category: FailureCategory::Internal,
        message: INTERRUPTED.to_owned(),
        resume_at: None,
    }
}

/// Uma resposta que manda "Olá" e para, com a conexão aberta, até o turno desistir dela.
fn hanging() -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
    )
    .ending(Ending::Hang)
}

/// Lê a reserva do turno por `db` até `done` aceitá-la, ou desiste depois da paciência.
fn lease_until(db: &Db, turn: TurnId, done: impl Fn(Option<TurnLease>) -> bool) -> TurnLease {
    let started = Instant::now();
    loop {
        let lease = db.turn_lease(turn).unwrap();
        if done(lease) {
            return lease.unwrap();
        }
        assert!(
            started.elapsed() < PATIENCE,
            "a reserva não chegou ao estado esperado: {lease:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_runtime_reserves_the_turn_it_runs_and_renews_the_reservation_while_it_runs() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let env = Env::with(&server, |options| {
        options.with_turn_lease(TTL, Duration::from_millis(20))
    })
    .await;

    let mut handle = env.start("Oi").await;
    assert_eq!(
        next(&mut handle).await,
        Some(TurnEvent::Text {
            index: 0,
            text: "Olá".to_owned()
        })
    );
    let db = env.other_connection();
    let lease = db.turn_lease(handle.turn()).unwrap().unwrap();
    assert_eq!(lease.owner, env.runtime.lease_owner());
    assert_eq!(
        lease.expires_at,
        Timestamp::from_millis(START.as_millis() + 30_000)
    );

    env.clock.advance(10_000);
    let renewed = lease_until(&db, handle.turn(), |lease| {
        lease.is_some_and(|lease| lease.expires_at.as_millis() == START.as_millis() + 40_000)
    });
    assert_eq!(renewed.owner, env.runtime.lease_owner());

    handle.cancel();
    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_options_the_reservation_lasts_thirty_seconds() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let env = Env::new(&server).await;

    let mut handle = env.start("Oi").await;
    next(&mut handle).await;
    let lease = env
        .other_connection()
        .turn_lease(handle.turn())
        .unwrap()
        .unwrap();

    assert_eq!(
        lease.expires_at,
        Timestamp::from_millis(START.as_millis() + 30_000)
    );
    handle.cancel();
    finish(handle).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_another_process_closed_for_an_expired_reservation_stops_as_it_was_recorded() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let env = Env::with(&server, |options| {
        options.with_turn_lease(TTL, Duration::from_millis(20))
    })
    .await;
    let mut handle = env.start("Oi").await;
    next(&mut handle).await;
    let thread = handle.thread();

    // O outro processo tem o relógio adiante do prazo de qualquer renovação deste.
    let later = FixedClock::at(Timestamp::from_millis(START.as_millis() + 3_600_000));
    let mut other = Db::open(&env.runtime.instance().database(), later).unwrap();
    let closed = other.close_expired_turn(thread).unwrap().unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(closed.state, interrupted());
    assert_eq!(outcome.turn, closed);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_closed_elsewhere_returns_its_saved_outcome_before_the_next_renewal() {
    let server = TestServer::start().await;
    server.reply(hanging());
    let env = Env::with(&server, |options| {
        options.with_turn_lease(TTL, Duration::from_secs(3_600))
    })
    .await;
    let mut handle = env.start("Oi").await;
    next(&mut handle).await;
    let later = FixedClock::at(Timestamp::from_millis(START.as_millis() + 60_000));
    let mut other = Db::open(&env.runtime.instance().database(), later).unwrap();
    let closed = other.close_expired_turn(handle.thread()).unwrap().unwrap();

    handle.cancel();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn, closed);
    assert_eq!(outcome.turn.state, interrupted());
    assert_eq!(server.requests().len(), 1);
}

/// Uma thread com um turno que um processo morto deixou aberto: reservado por outro dono até
/// 30 s depois de [`START`], com "Olá" já gravado na resposta.
async fn orphan(env: &Env) -> (Db, ThreadId, TurnId) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let mut db = Db::open(&env.runtime.instance().database(), Arc::clone(&env.clock)).unwrap();
    let thread = db.create_thread(opened.opened.checkout.id, None).unwrap();
    let model = trama_core::ModelRef {
        provider_id: "anthropic".to_owned(),
        model_id: "claude-opus-5-5".to_owned(),
        effort: None,
    };
    let (turn, _) = db
        .submit_prompt(thread.id, text_blocks("Oi"), model, thread.mutation_version)
        .unwrap()
        .turn()
        .unwrap();
    db.claim_turn(turn.id, LeaseOwnerId::new(), TTL).unwrap();
    let version = db.thread(thread.id).unwrap().mutation_version;
    db.append_message(turn.id, Role::Assistant, text_blocks("Olá"), version)
        .unwrap();
    (db, thread.id, turn.id)
}

fn messages(record: &TurnRecord) -> Vec<(Role, Vec<ContentBlock>)> {
    record
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_open_turn_a_dead_process_left_behind_is_closed_as_interrupted_with_its_partial() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (db, thread, turn) = orphan(&env).await;

    assert_eq!(env.runtime.close_expired_turn(thread).await.unwrap(), None);
    env.clock.advance(30_001);
    let closed = env.runtime.close_expired_turn(thread).await.unwrap();

    let closed = closed.unwrap();
    assert_eq!(closed.id, turn);
    assert_eq!(closed.state, interrupted());
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(
        messages(&transcript.turns[0]),
        [
            (Role::User, text_blocks("Oi")),
            (Role::Assistant, text_blocks("Olá"))
        ]
    );
    assert_eq!(server.requests().len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_a_thread_a_dead_process_left_running_closes_that_turn_and_starts_a_new_one() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["De volta"]) + &message_end("end_turn", 2),
    ));
    let env = Env::new(&server).await;
    let (db, thread, turn) = orphan(&env).await;

    let refused = env
        .runtime
        .prompt_thread(thread, Prompt::text("Ainda aí?"))
        .await
        .unwrap_err();
    env.clock.advance(30_001);
    let handle = env
        .runtime
        .prompt_thread(thread, Prompt::text("Ainda aí?"))
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(refused, RuntimeError::TurnOpen { turn: open, .. } if open == turn),
        "{refused:?}"
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = db.load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].turn.state, interrupted());
    assert_eq!(
        messages(&transcript.turns[1]),
        [
            (Role::User, text_blocks("Ainda aí?")),
            (Role::Assistant, text_blocks("De volta"))
        ]
    );
    assert_eq!(
        server.requests()[0].json()["messages"][1]["content"][0]["text"],
        "Olá"
    );
}
