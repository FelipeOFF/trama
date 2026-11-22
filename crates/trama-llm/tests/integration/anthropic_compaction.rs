//! A compactação nativa da Anthropic (beta `compact-2026-01-12`, H18): o request pede a
//! compactação no gatilho, o bloco `compaction` chega no stream e volta no request seguinte no
//! lugar das mensagens que ele resume.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{
    MODEL, compaction_block, message_end, message_start, provider, text, text_block,
};
use common::{Reply, TestServer, collect, message};
use serde_json::{Value, json};
use trama_core::{NativeCompaction, Role};
use trama_llm::{CancellationToken, Outcome, Provider, Request, StreamEvent};

/// O corpo do único request que o servidor recebeu para este request.
async fn sent_body(request: Request) -> Value {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &message_end("end_turn", 1),
    ));
    collect(provider(&server).stream(request, CancellationToken::new())).await;
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    requests[0].json()
}

#[tokio::test]
async fn the_request_asks_for_compaction_at_the_trigger_with_a_summary_that_calls_no_tool() {
    let mut request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    request.compact_at = Some(150_000);

    let body = sent_body(request).await;

    let edits = body["context_management"]["edits"].as_array().unwrap();
    assert_eq!(edits.len(), 1, "{body}");
    assert_eq!(edits[0]["type"], "compact_20260112");
    assert_eq!(
        edits[0]["trigger"],
        json!({ "type": "input_tokens", "value": 150_000 })
    );
    let instructions = edits[0]["instructions"].as_str().unwrap();
    assert!(
        instructions.contains("Do not call any tools"),
        "{instructions}"
    );
}

#[tokio::test]
async fn a_trigger_below_the_minimum_of_the_api_goes_at_the_minimum() {
    let mut request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    request.compact_at = Some(20_000);

    let body = sent_body(request).await;

    assert_eq!(
        body["context_management"]["edits"][0]["trigger"]["value"],
        50_000
    );
}

#[tokio::test]
async fn without_the_trigger_the_request_does_not_ask_for_compaction() {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let body = sent_body(request).await;

    assert!(body.get("context_management").is_none(), "{body}");
}

#[tokio::test]
async fn the_compacted_start_goes_first_in_the_reply_that_followed_it() {
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::Assistant, "Feito."),
            message(Role::User, "E agora?"),
        ],
        1024,
    );
    request.compacted = Some(NativeCompaction::Anthropic {
        content: "Resumo da conversa.".to_owned(),
    });

    let body = sent_body(request).await;

    assert_eq!(
        body["messages"],
        json!([
            { "role": "assistant", "content": [
                { "type": "compaction", "content": "Resumo da conversa." },
                { "type": "text", "text": "Feito." },
            ] },
            { "role": "user", "content": [{ "type": "text", "text": "E agora?" }] },
        ])
    );
}

#[tokio::test]
async fn the_compacted_start_opens_the_messages_when_they_start_with_the_person() {
    let mut request = Request::new(MODEL, vec![message(Role::User, "E agora?")], 1024);
    request.compacted = Some(NativeCompaction::Anthropic {
        content: "Resumo da conversa.".to_owned(),
    });

    let body = sent_body(request).await;

    assert_eq!(
        body["messages"],
        json!([
            { "role": "assistant", "content": [
                { "type": "compaction", "content": "Resumo da conversa." },
            ] },
            { "role": "user", "content": [{ "type": "text", "text": "E agora?" }] },
        ])
    );
}

#[tokio::test]
async fn a_compaction_block_in_the_stream_arrives_whole_and_stays_out_of_the_content() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Continuando."])
            + &message_end("end_turn", 7),
    ));
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let events = collect(provider(&server).stream(request, CancellationToken::new())).await;

    let compacted: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Compacted { native, .. } => Some(native.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(
        compacted,
        [NativeCompaction::Anthropic {
            content: "Resumo da conversa.".to_owned()
        }]
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert!(matches!(end.outcome, Outcome::Completed { .. }));
    assert_eq!(end.content, [text("Continuando.")]);
}

#[tokio::test]
async fn the_usage_of_a_reply_with_iterations_is_the_saturating_sum_over_them() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Continuando."])
            + &common::sse(
                "message_delta",
                json!({
                    "type": "message_delta",
                    "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                    "usage": {
                        "input_tokens": 12, "output_tokens": 7,
                        "iterations": [
                            {
                                "input_tokens": 9000, "output_tokens": 400,
                                "cache_creation_input_tokens": 100,
                                "cache_read_input_tokens": 8000
                            },
                            {
                                "input_tokens": 12, "output_tokens": 7,
                                "cache_creation_input_tokens": null,
                                "cache_read_input_tokens": 5
                            }
                        ]
                    }
                }),
            )
            + &common::sse("message_stop", json!({ "type": "message_stop" })),
    ));
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let events = collect(provider(&server).stream(request, CancellationToken::new())).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.usage,
        Some(trama_core::TokenUsage {
            input: 9012,
            output: 407,
            cache_read: 8005,
            cache_write: 100,
            cache_write_split: None,
        })
    );
}

#[tokio::test]
async fn a_compaction_block_without_a_summary_compacts_nothing() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, None)
            + &text_block(1, &["Continuando."])
            + &message_end("end_turn", 7),
    ));
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let events = collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert!(
        !events
            .iter()
            .any(|event| matches!(event, StreamEvent::Compacted { .. })),
        "{events:?}"
    );
}
