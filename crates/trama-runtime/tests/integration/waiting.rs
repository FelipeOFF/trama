//! O limite de uso com horário de volta pela API do runtime (H07, D17): o turno espera em
//! `waiting` até o horário e retoma nele, o cancelamento durante a espera encerra o turno, e com a
//! retomada automática desligada o turno termina `failed` com o horário gravado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::Duration;

use common::anthropic::{api_error, message_end, message_start, text_block};
use common::{Env, Reply, START, TestServer, eventually, finish, next, reply, text_blocks};
use trama_core::{FailureCategory, Role, StopReason, Timestamp, TurnState};
use trama_runtime::{Prompt, RuntimeError, SettingsError, TurnEvent};

/// O 429 de um limite de uso que só volta daqui a uma hora, além do que o retry espera.
fn usage_limit() -> Reply {
    api_error(429, "rate_limit_error", "limite de uso").header("retry-after", "3600")
}

fn hello() -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1))
}

/// Um runtime que confere o horário da volta a cada 10 ms.
async fn env(server: &TestServer) -> Env {
    Env::with(server, |options| {
        options.with_resume_check(Duration::from_millis(10))
    })
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_usage_limit_with_a_return_time_waits_and_resumes_the_turn_at_that_time() {
    let server = TestServer::start().await;
    server.reply(usage_limit());
    server.reply(hello());
    let env = env(&server).await;

    let mut handle = env.start("Oi").await;
    let thread = handle.thread();
    let Some(TurnEvent::Waiting { resume_at }) = next(&mut handle).await else {
        panic!("o turno não foi para waiting");
    };
    let waiting = eventually(&env.other_connection(), thread, |transcript| {
        transcript.turns[0].turn.state == TurnState::Waiting { resume_at }
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(server.requests().len(), 1);

    env.clock.advance(resume_at.as_millis() - START.as_millis());
    let (events, outcome) = finish(handle).await;

    assert!(resume_at.as_millis() > START.as_millis());
    assert_eq!(waiting.turns.len(), 1);
    assert_eq!(events.first(), Some(&TurnEvent::Resumed));
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(server.requests().len(), 2);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text_blocks("Oi")),
            (Role::Assistant, text_blocks("Oi"))
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_while_the_turn_waits_ends_it_cancelled() {
    let server = TestServer::start().await;
    server.reply(usage_limit());
    let env = env(&server).await;

    let mut handle = env.start("Oi").await;
    assert!(matches!(
        next(&mut handle).await,
        Some(TurnEvent::Waiting { .. })
    ));
    handle.cancel();
    let (events, outcome) = finish(handle).await;

    assert_eq!(events, []);
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(server.requests().len(), 1);
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    assert_eq!(reply(&transcript), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_auto_resume_off_the_usage_limit_fails_the_turn_with_the_return_time() {
    let server = TestServer::start().await;
    server.reply(usage_limit());
    let env = env(&server).await;
    fs::write(
        env.instance().join("settings.json"),
        r#"{ "auto_resume": false }"#,
    )
    .unwrap();

    let (events, outcome) = finish(env.start("Oi").await).await;

    assert_eq!(events, []);
    let TurnState::Failed {
        category,
        resume_at: Some(resume_at),
        ..
    } = outcome.turn.state
    else {
        panic!("o turno não falhou com o horário: {:?}", outcome.turn.state);
    };
    assert_eq!(category, FailureCategory::RateLimited);
    assert!(resume_at > Timestamp::from_millis(START.as_millis()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_auto_resume_that_is_not_a_boolean_is_refused_before_the_thread_is_created() {
    let server = TestServer::start().await;
    let env = env(&server).await;
    fs::write(
        env.instance().join("settings.json"),
        r#"{ "auto_resume": "sim" }"#,
    )
    .unwrap();
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(opened.opened.checkout.id, Prompt::text("Oi"))
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            RuntimeError::Settings(SettingsError::Invalid { key, .. }) if key == "auto_resume"
        ),
        "{refused:?}"
    );
    assert!(refused.is_usage());
    assert_eq!(server.requests().len(), 0);
}
