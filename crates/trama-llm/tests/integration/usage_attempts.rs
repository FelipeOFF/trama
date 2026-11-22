//! O uso que o stream entrega: as duas parcelas da gravação de cache da Anthropic, somadas nas
//! iterações (J41), e o uso de cada tentativa ao lado do total (F32).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::{
    MODEL, api_error, ask, block_start, cache_usage, delta, error_event, message_end,
    message_start, message_start_with, text_block, usage, with_iterations,
};
use common::{Ending, Reply, TestServer, collect, message, next};
use serde_json::json;
use trama_core::{CacheWriteSplit, Role, TokenUsage};
use trama_llm::{
    Anthropic, CancellationToken, EventStream, Outcome, Provider, Request, RetryPolicy, StreamEnd,
    StreamEvent,
};

fn end(events: &[StreamEvent]) -> &StreamEnd {
    match events.last() {
        Some(StreamEvent::End(end)) => end,
        last => panic!("o stream não terminou com o fim: {last:?}"),
    }
}

const fn cached(
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
    split: Option<(u64, u64)>,
) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read,
        cache_write,
        cache_write_split: match split {
            Some((five_minutes, one_hour)) => Some(CacheWriteSplit {
                five_minutes,
                one_hour,
            }),
            None => None,
        },
    }
}

#[tokio::test]
async fn the_cache_creation_detail_comes_as_the_two_parcels() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, Some((20, 30))))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let expected = cached(100, 7, 30, 50, Some((20, 30)));
    assert_eq!(end(&events).usage, Some(expected));
    assert_eq!(end(&events).attempts, [expected]);
}

#[tokio::test]
async fn without_the_detail_the_parcels_stay_unknown() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 30, 50, None))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(end(&events).usage, Some(cached(100, 7, 30, 50, None)));
}

#[tokio::test]
async fn the_iterations_add_up_the_parcels_and_the_other_tokens() {
    let server = TestServer::start().await;
    let usage = with_iterations(
        cache_usage(1, 1, 1, Some((1, 1))),
        vec![
            json!({
                "input_tokens": 100, "output_tokens": 10,
                "cache_read_input_tokens": 5, "cache_creation_input_tokens": 40,
                "cache_creation": { "ephemeral_5m_input_tokens": 15, "ephemeral_1h_input_tokens": 25 }
            }),
            json!({
                "input_tokens": 20, "output_tokens": 3,
                "cache_read_input_tokens": 60, "cache_creation_input_tokens": 8,
                "cache_creation": { "ephemeral_5m_input_tokens": 0, "ephemeral_1h_input_tokens": 8 }
            }),
        ],
    );
    server.reply(Reply::sse(
        message_start_with("msg_1", usage) + &text_block(0, &["Oi"]) + &message_end_without_usage(),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        end(&events).usage,
        Some(cached(120, 13, 65, 48, Some((15, 33))))
    );
}

/// O fim da mensagem sem `usage`, para o uso das iterações ficar como veio.
fn message_end_without_usage() -> String {
    common::sse(
        "message_delta",
        json!({ "type": "message_delta", "delta": { "stop_reason": "end_turn" }, "usage": {} }),
    ) + &common::sse("message_stop", json!({ "type": "message_stop" }))
}

/// Uma política que repete na hora, para os testes não esperarem.
const fn at_once() -> RetryPolicy {
    RetryPolicy {
        provider_delay: Duration::ZERO,
        provider_max_delay: Duration::ZERO,
        provider_retries: 4,
        network_delay: Duration::ZERO,
        network_retries: 4,
        jitter: 0.0,
        rate_limit_cutoff: Duration::from_secs(60),
    }
}

fn ask_with(server: &TestServer, retry: RetryPolicy, cancel: CancellationToken) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    Anthropic::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(retry)
        .stream(request, cancel)
}

#[tokio::test]
async fn each_measured_attempt_keeps_its_own_usage_and_the_total_counts_it_once() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 9)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Meio" }))
            + &error_event("overloaded_error", "Overloaded"),
    ));
    server.reply(Reply::sse(
        message_start_with("msg_2", cache_usage(9, 4, 6, Some((6, 0))))
            + &text_block(0, &["Inteiro"])
            + &message_end("end_turn", 5),
    ));

    let events = collect(ask_with(&server, at_once(), CancellationToken::new())).await;

    let retried: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Retrying { usage, .. } => Some(*usage),
            _ => None,
        })
        .collect();
    assert_eq!(retried, [Some(usage(9, 1))]);
    let second = cached(9, 5, 4, 6, Some((6, 0)));
    let end = end(&events);
    assert_eq!(end.attempts, [usage(9, 1), second]);
    // A primeira tentativa não tem o detalhe: o total fica sem as parcelas.
    assert_eq!(end.usage, Some(cached(18, 6, 4, 6, None)));
}

#[tokio::test]
async fn an_attempt_that_fails_before_the_usage_leaves_no_attempt() {
    let server = TestServer::start().await;
    server.reply(api_error(500, "api_error", "Internal server error"));
    server.reply(Reply::sse(
        message_start("msg_2", 9) + &text_block(0, &["Inteiro"]) + &message_end("end_turn", 5),
    ));

    let events = collect(ask_with(&server, at_once(), CancellationToken::new())).await;

    let retried: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Retrying { usage, .. } => Some(*usage),
            _ => None,
        })
        .collect();
    assert_eq!(retried, [None]);
    assert_eq!(end(&events).attempts, [usage(9, 5)]);
}

#[tokio::test]
async fn a_stream_that_fails_before_any_usage_ends_without_attempts() {
    let server = TestServer::start().await;
    server.reply(api_error(400, "invalid_request_error", "ruim"));

    let events = collect(ask_with(&server, at_once(), CancellationToken::new())).await;

    assert!(matches!(end(&events).outcome, Outcome::Failed(_)));
    assert_eq!(end(&events).usage, None);
    assert_eq!(end(&events).attempts, []);
}

#[tokio::test]
async fn cancelling_mid_stream_keeps_the_partial_usage_of_the_attempt() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 9)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Meio" })),
        )
        .ending(Ending::Hang),
    );
    let cancel = CancellationToken::new();
    let mut stream = ask_with(&server, at_once(), cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::Text { .. }) {
            break;
        }
    }
    cancel.cancel();

    let rest = collect(stream).await;
    let end = end(&rest);
    assert_eq!(end.outcome, Outcome::Cancelled);
    assert_eq!(end.attempts, [usage(9, 1)]);
    assert_eq!(end.usage, Some(usage(9, 1)));
}
