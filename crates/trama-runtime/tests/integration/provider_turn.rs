//! O turno de provider pela API do runtime: o prompt numa thread nova, a resposta em eventos, o
//! parcial gravado enquanto ela chega e o fechamento do turno, contra o servidor local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{
    api_error, block_start, block_stop, delta, error_event, message_end, message_start, text_block,
    usage,
};
use common::{
    Ending, Env, KEY, Piece, Reply, TestServer, eventually, finish, next, reply, text_blocks,
};
use serde_json::json;
use tokio::sync::Notify;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, StopReason, TurnState};
use trama_runtime::TurnEvent;

fn text(index: usize, text: &str) -> TurnEvent {
    TurnEvent::Text {
        index,
        text: text.to_owned(),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_in_a_new_thread_streams_the_reply_and_records_the_completed_turn() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Olá", ", mundo"])
            + &message_end("end_turn", 7),
    ));
    let env = Env::new(&server).await;

    let handle = env.start("Oi").await;
    let thread = handle.thread();
    let turn = handle.turn();
    let (events, outcome) = finish(handle).await;

    assert_eq!(events, [text(0, "Olá"), text(0, ", mundo")]);
    assert_eq!(outcome.turn.id, turn);
    assert_eq!(outcome.turn.thread_id, thread);
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.usage, Some(usage(12, 7).resolved(None)));
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 1);
    let record = &transcript.turns[0];
    assert_eq!(record.turn, outcome.turn);
    let messages: Vec<_> = common::conversation(&record.messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text_blocks("Oi")),
            (Role::Assistant, text_blocks("Olá, mundo")),
        ]
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/messages");
    assert_eq!(requests[0].header("x-api-key"), Some(KEY));
    // O conteúdo do system é conferido nos testes do prompt de sistema, as tools oferecidas, em
    // `rounds.rs`, e o pedido de compactação, em `compaction.rs`.
    let mut body = common::without_checkout_path(&requests[0].json());
    let sent = body.as_object_mut().unwrap();
    // O cache do prompt de 1 h da Anthropic: o system em blocos e o marcador no topo; os pontos
    // do marcador são conferidos em `prompt_cache.rs`.
    assert!(
        sent.remove("system")
            .is_some_and(|system| system.is_array())
    );
    assert_eq!(
        sent.remove("cache_control"),
        Some(json!({ "type": "ephemeral", "ttl": "1h" }))
    );
    assert!(sent.remove("tools").is_some());
    assert_eq!(sent.remove("tool_choice"), Some(json!({ "type": "auto" })));
    assert!(sent.remove("context_management").is_some());
    assert_eq!(
        body,
        json!({
            "model": "claude-opus-5-5",
            "max_tokens": 32_000,
            "stream": true,
            "messages": [{ "role": "user", "content": [{ "type": "text", "text": "Oi" }] }],
        })
    );
}

/// Uma resposta de texto que para depois do primeiro pedaço até o teste liberar o resto.
fn held_reply(first: &str, release: &Arc<Notify>, rest: &str) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": first })),
    )
    .then(Piece::Wait(Arc::clone(release)))
    .then(Piece::Bytes(
        (delta(0, json!({ "type": "text_delta", "text": rest }))
            + &block_stop(0)
            + &message_end("end_turn", 7))
            .into_bytes(),
    ))
}

#[tokio::test(flavor = "multi_thread")]
async fn another_connection_sees_the_partial_reply_while_the_turn_streams() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(held_reply("Olá", &release, ", mundo"));
    let env = Env::new(&server).await;
    let other = env.other_connection();

    let mut handle = env.start("Oi").await;
    assert_eq!(next(&mut handle).await, Some(text(0, "Olá")));
    let streaming = eventually(&other, handle.thread(), |transcript| {
        reply(transcript) == Some(text_blocks("Olá").as_slice())
    });
    let thread = handle.thread();
    release.notify_one();
    let (_, outcome) = finish(handle).await;

    assert_eq!(streaming.turns[0].turn.state, TurnState::Streaming);
    let partial = common::conversation(&streaming.turns[0].messages)[1];
    let done = other.load_transcript(thread).unwrap();
    let last = common::conversation(&done.turns[0].messages)[1];
    assert_eq!(common::conversation(&done.turns[0].messages).len(), 2);
    assert_eq!(
        last.id, partial.id,
        "a resposta final atualiza o parcial no lugar"
    );
    assert_eq!(last.content, text_blocks("Olá, mundo"));
    assert_eq!(done.turns[0].turn, outcome.turn);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_block_is_recorded_when_it_ends_even_before_the_next_batch() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 30)
                + &block_start(
                    0,
                    json!({ "type": "thinking", "thinking": "", "signature": "" }),
                )
                + &delta(0, json!({ "type": "thinking_delta", "thinking": "Penso" }))
                + &delta(
                    0,
                    json!({ "type": "signature_delta", "signature": "assinatura-1" }),
                )
                + &block_stop(0)
                + &block_start(1, json!({ "type": "text", "text": "" }))
                + &delta(1, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(
            (delta(1, json!({ "type": "text_delta", "text": ", mundo" }))
                + &block_stop(1)
                + &message_end("end_turn", 9))
                .into_bytes(),
        )),
    );
    let env = Env::with(&server, |options| {
        options.with_flush_interval(Duration::from_secs(3600))
    })
    .await;
    let other = env.other_connection();
    let thinking = ContentBlock::Thinking(Reasoning::Anthropic {
        thinking: "Penso".to_owned(),
        signature: "assinatura-1".to_owned(),
    });

    let mut handle = env.start("Pense e responda").await;
    assert_eq!(
        next(&mut handle).await,
        Some(TurnEvent::Thinking {
            index: 0,
            text: "Penso".to_owned()
        })
    );
    assert_eq!(next(&mut handle).await, Some(text(1, "Olá")));
    let thread = handle.thread();
    eventually(&other, thread, |transcript| {
        reply(transcript) == Some([thinking.clone()].as_slice())
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let mid_block = other.load_transcript(thread).unwrap();
    release.notify_one();
    finish(handle).await;

    assert_eq!(
        reply(&mid_block),
        Some([thinking.clone()].as_slice()),
        "o texto do bloco aberto espera o fim do bloco"
    );
    let done = other.load_transcript(thread).unwrap();
    assert_eq!(
        reply(&done),
        Some([thinking, text_blocks("Olá, mundo").remove(0)].as_slice())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_request_fails_the_turn_with_the_category_and_the_api_error() {
    let server = TestServer::start().await;
    server.reply(api_error(401, "authentication_error", "invalid x-api-key"));
    let env = Env::new(&server).await;

    let handle = env.start("Oi").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_eq!(events, []);
    assert_eq!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::Authentication,
            message: "API Error: 401 invalid x-api-key".to_owned(),
            resume_at: None,
        }
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].turn, outcome.turn);
    assert_eq!(reply(&transcript), None, "sem resposta, só o prompt fica");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failure_in_the_middle_of_the_reply_keeps_the_partial() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Olá" }))
            + &error_event("invalid_request_error", "pedido recusado"),
    ));
    let env = Env::new(&server).await;

    let handle = env.start("Oi").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_eq!(events, [text(0, "Olá")]);
    assert_eq!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::InvalidRequest,
            message: "API Error: pedido recusado".to_owned(),
            resume_at: None,
        }
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(reply(&transcript), Some(text_blocks("Olá").as_slice()));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_key_the_turn_fails_as_authentication_before_reaching_the_provider() {
    let server = TestServer::start().await;
    let base_url = server.base_url();
    let env = Env::with(&server, move |options| {
        options.with_env(common::without_agent(move |name| {
            (name == "ANTHROPIC_BASE_URL").then(|| base_url.clone())
        }))
    })
    .await;

    let (_, outcome) = finish(env.start("Oi").await).await;

    let TurnState::Failed {
        category, message, ..
    } = &outcome.turn.state
    else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(*category, FailureCategory::Authentication);
    assert!(message.contains("ANTHROPIC_API_KEY"), "{message}");
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_retried_request_discards_the_partial_of_the_failed_attempt() {
    let server = TestServer::start().await;
    let cut = Arc::new(Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .then(Piece::Wait(Arc::clone(&cut)))
        .ending(Ending::Cut),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 12) + &text_block(0, &["Oi de novo"]) + &message_end("end_turn", 4),
    ));
    let env = Env::new(&server).await;
    let other = env.other_connection();

    let mut handle = env.start("Oi").await;
    let thread = handle.thread();
    assert_eq!(next(&mut handle).await, Some(text(0, "Olá")));
    eventually(&other, thread, |transcript| {
        reply(transcript) == Some(text_blocks("Olá").as_slice())
    });
    cut.notify_one();
    let (events, outcome) = finish(handle).await;

    let [
        TurnEvent::Retrying {
            attempt: 1,
            category: FailureCategory::Network,
            ..
        },
        again,
    ] = events.as_slice()
    else {
        panic!("o turno não refez o request: {events:?}");
    };
    assert_eq!(*again, text(0, "Oi de novo"));
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let transcript = other.load_transcript(thread).unwrap();
    assert_eq!(common::conversation(&transcript.turns[0].messages).len(), 2);
    assert_eq!(
        reply(&transcript),
        Some(text_blocks("Oi de novo").as_slice())
    );
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_turn_keeps_the_partial_and_ends_cancelled() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Hang),
    );
    let env = Env::new(&server).await;

    let mut handle = env.start("Oi").await;
    let thread = handle.thread();
    assert_eq!(next(&mut handle).await, Some(text(0, "Olá")));
    handle.cancel();
    let (events, outcome) = finish(handle).await;

    assert_eq!(events, []);
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(outcome.turn.usage, Some(usage(12, 1).resolved(None)));
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].turn, outcome.turn);
    assert_eq!(reply(&transcript), Some(text_blocks("Olá").as_slice()));
}
