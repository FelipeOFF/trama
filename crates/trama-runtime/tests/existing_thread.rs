//! O prompt numa thread que já existe pela API do runtime: o turno seguinte com o transcript
//! anterior no request e as recusas com o motivo (D05, D10).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::time::Duration;

use common::anthropic::{
    block_start, block_stop, delta, listed, listing, message_end, message_start, text_block,
};
use common::{Env, Piece, Reply, TestServer, finish, next, text_blocks};
use serde_json::json;
use trama_core::{Role, StopReason, ThreadId, TurnState};
use trama_db::DbError;
use trama_runtime::{Prompt, RuntimeError};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_to_an_existing_thread_opens_the_next_turn_with_the_transcript_before_it() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let env = Env::new(&server).await;
    let first = env.start("Oi").await;
    let thread = first.thread();
    finish(first).await;

    let second = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap();
    let turn = second.turn();
    assert_eq!(second.thread(), thread);
    let (_, outcome) = finish(second).await;

    assert_eq!(outcome.turn.id, turn);
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    let messages: Vec<_> = transcript.turns[1]
        .messages
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text_blocks("De novo")),
            (Role::Assistant, text_blocks("Segunda")),
        ]
    );
    assert_eq!(
        server.requests()[1].json()["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Oi" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Primeira" }] },
            { "role": "user", "content": [{ "type": "text", "text": "De novo" }] },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_an_open_turn_refuses_the_prompt_without_queueing_it() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Primeira" })),
        )
        .then(Piece::Pause(Duration::from_secs(1)))
        .then(Piece::Bytes(
            (block_stop(0) + &message_end("end_turn", 3)).into_bytes(),
        )),
    );
    let env = Env::new(&server).await;
    let mut first = env.start("Oi").await;
    let thread = first.thread();
    let open = first.turn();
    next(&mut first).await;

    let refused = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap_err();

    assert!(
        matches!(
            refused,
            RuntimeError::TurnOpen { thread: refused_thread, turn } if refused_thread == thread && turn == open
        ),
        "{refused:?}"
    );
    assert!(refused.to_string().contains("turno aberto"), "{refused}");
    let other = env.other_connection();
    assert_eq!(other.queue(thread).unwrap(), []);
    finish(first).await;
    assert_eq!(other.load_transcript(thread).unwrap().turns.len(), 1);
}

/// Uma thread nova com um turno concluído.
async fn answered_thread(env: &Env) -> ThreadId {
    let first = env.start("Oi").await;
    let thread = first.thread();
    finish(first).await;
    thread
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_thread_refuses_the_prompt_until_it_is_unarchived() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    let env = Env::new(&server).await;
    let thread = answered_thread(&env).await;
    let mut other = env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    other.set_archived(thread, true, version).unwrap();

    let refused = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap_err();

    assert!(
        matches!(refused, RuntimeError::ThreadArchived { thread: refused } if refused == thread),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!("a thread {thread} está arquivada e não aceita prompt até ser desarquivada")
    );
    assert_eq!(other.load_transcript(thread).unwrap().turns.len(), 1);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_whose_checkout_is_gone_refuses_the_prompt_with_the_missing_path() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    let env = Env::new(&server).await;
    let thread = answered_thread(&env).await;
    let root = env.project().canonicalize().unwrap();
    std::fs::remove_dir_all(&root).unwrap();

    let refused = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            RuntimeError::CheckoutUnavailable { thread: refused, root: missing }
                if *refused == thread && *missing == root
        ),
        "{refused:?}"
    );
    assert_eq!(
        refused.to_string(),
        format!(
            "a thread {thread} não aceita prompt: o checkout dela não existe mais em {}; abra o \
             checkout no caminho novo",
            root.display()
        )
    );
    let other = env.other_connection();
    assert_eq!(other.load_transcript(thread).unwrap().turns.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_does_not_exist_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;

    let refused = env
        .runtime
        .prompt_thread(ThreadId::new(), Prompt::text("Oi"))
        .await
        .unwrap_err();

    assert!(
        matches!(
            refused,
            RuntimeError::Db(DbError::NotFound {
                entity: "thread",
                ..
            })
        ),
        "{refused:?}"
    );
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_keeps_the_model_of_the_thread_unless_the_prompt_asks_for_another() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("da-thread", 10_000),
        ]),
    );
    for text in ["Um", "Dois", "Três"] {
        server.reply(answer(text));
    }
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let first = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model("anthropic/da-thread".parse().unwrap()),
        )
        .await
        .unwrap();
    let thread = first.thread();
    finish(first).await;

    let kept = env
        .runtime
        .prompt_thread(thread, Prompt::text("De novo"))
        .await
        .unwrap();
    let kept = finish(kept).await.1;
    let switched = env
        .runtime
        .prompt_thread(
            thread,
            Prompt::text("Troca").with_model("anthropic/claude-opus-5-5".parse().unwrap()),
        )
        .await
        .unwrap();
    let switched = finish(switched).await.1;

    assert_eq!(kept.turn.model.model_id, "da-thread");
    assert_eq!(switched.turn.model.model_id, "claude-opus-5-5");
    let models: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.json()["model"].clone())
        .collect();
    assert_eq!(models, ["da-thread", "da-thread", "claude-opus-5-5"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_thread_says_why_before_the_requested_model_is_checked() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    let env = Env::new(&server).await;
    let thread = answered_thread(&env).await;
    let mut other = env.other_connection();
    let version = other.thread(thread).unwrap().mutation_version;
    other.set_archived(thread, true, version).unwrap();

    let refused = env
        .runtime
        .prompt_thread(
            thread,
            Prompt::text("De novo").with_model("nao-existe/modelo".parse().unwrap()),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(refused, RuntimeError::ThreadArchived { .. }),
        "{refused:?}"
    );
}
