//! O retry do stream pela `OpenAI`: o 404 temporário da `OpenAI`, as falhas que não repetem e o
//! cancelamento durante a espera (F03, F05, F07, F21).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::{failed, text};
use common::openai::{
    MODEL, api_error, completed, created, event, message_item, message_json, usage_json,
};
use common::{Reply, TestServer, collect, message, next};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason};
use trama_llm::{
    CancellationToken, EventStream, Failure, OpenAi, Outcome, Provider, Request, RetryPolicy,
    StreamEnd, StreamEvent,
};

/// Uma política com esperas curtas e sem jitter, para os testes saberem cada espera.
const fn fast() -> RetryPolicy {
    RetryPolicy {
        provider_delay: Duration::from_millis(5),
        provider_max_delay: Duration::from_millis(20),
        provider_retries: 4,
        network_delay: Duration::from_millis(1),
        network_retries: 5,
        jitter: 0.0,
        rate_limit_cutoff: Duration::from_secs(60),
    }
}

/// Uma política com a primeira espera de uma hora, para cancelar no meio dela: muito além da
/// paciência dos testes.
const fn slow() -> RetryPolicy {
    RetryPolicy {
        provider_delay: Duration::from_secs(3600),
        provider_max_delay: Duration::from_secs(3600),
        ..fast()
    }
}

fn ask_with(server: &TestServer, retry: RetryPolicy, cancel: CancellationToken) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    OpenAi::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(retry)
        .stream(request, cancel)
}

fn success() -> Reply {
    Reply::sse(
        created("resp_2")
            + &message_item(0, "msg_2", &["Inteiro"])
            + &completed(
                "resp_2",
                json!([message_json("msg_2", "Inteiro")]),
                usage_json(4, 0, 2),
            ),
    )
}

#[tokio::test]
async fn a_404_from_openai_is_temporary_and_the_request_is_redone() {
    let server = TestServer::start().await;
    server.reply(api_error(
        404,
        Some("invalid_request_error"),
        Some("model_not_found"),
        "The model does not exist",
    ));
    server.reply(success());

    let events = collect(ask_with(&server, fast(), CancellationToken::new())).await;

    assert_eq!(
        events[0],
        StreamEvent::Retrying {
            attempt: 1,
            wait: Duration::from_millis(5),
            failure: Failure::new(
                FailureCategory::InvalidRequest,
                Some(404),
                "The model does not exist"
            ),
            usage: None,
        }
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(end.content, [text("Inteiro")]);
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn a_404_that_keeps_coming_gives_up_after_the_provider_retries() {
    let server = TestServer::start().await;
    for _ in 0..5 {
        server.reply(api_error(404, None, None, "sumiu"));
    }

    let events = collect(ask_with(&server, fast(), CancellationToken::new())).await;

    let retries = events
        .iter()
        .filter(|event| matches!(event, StreamEvent::Retrying { .. }))
        .count();
    assert_eq!(retries, 4);
    assert_eq!(failed(&events).0.category, FailureCategory::NotFound);
    assert_eq!(server.requests().len(), 5);
}

#[tokio::test]
async fn only_temporary_failures_repeat() {
    let cases = [
        (
            api_error(400, Some("invalid_request_error"), None, "torto"),
            false,
        ),
        (
            api_error(401, Some("authentication_error"), None, "sem chave"),
            false,
        ),
        (
            api_error(
                429,
                Some("insufficient_quota"),
                Some("insufficient_quota"),
                "sem saldo",
            ),
            false,
        ),
        (
            api_error(429, Some("tokens"), Some("rate_limit_exceeded"), "devagar"),
            true,
        ),
        (api_error(500, Some("server_error"), None, "quebrou"), true),
        (api_error(404, None, None, "sumiu"), true),
    ];

    for (reply, repeats) in cases {
        let server = TestServer::start().await;
        server.reply(reply);
        server.reply(success());
        collect(ask_with(&server, fast(), CancellationToken::new())).await;
        let expected = if repeats { 2 } else { 1 };
        assert_eq!(server.requests().len(), expected, "repete = {repeats}");
    }
}

#[tokio::test]
async fn a_failure_mid_stream_redoes_the_request_and_discards_the_partial() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Meio"])
            + &event(json!({ "type": "error", "code": "server_error", "message": "quebrou" })),
    ));
    server.reply(success());

    let events = collect(ask_with(&server, fast(), CancellationToken::new())).await;

    assert!(
        events.contains(&StreamEvent::Retrying {
            attempt: 1,
            wait: Duration::from_millis(5),
            failure: Failure::new(FailureCategory::ServerError, None, "quebrou"),
            usage: None,
        }),
        "{events:?}"
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(end.content, [text("Inteiro")]);
}

#[tokio::test]
async fn cancelling_while_waiting_for_a_retry_ends_at_once_without_the_discarded_partial() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Meio"])
            + &event(json!({ "type": "error", "code": "server_error", "message": "quebrou" })),
    ));
    let cancel = CancellationToken::new();
    let mut stream = ask_with(&server, slow(), cancel.clone());

    while let Some(event) = next(&mut stream).await {
        if matches!(event, StreamEvent::Retrying { .. }) {
            break;
        }
    }
    cancel.cancel();

    let end = tokio::time::timeout(common::PATIENCE, stream.next())
        .await
        .expect("o cancelamento esperou o fim da espera");
    assert_eq!(
        end,
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Cancelled,
            content: vec![],
            usage: None,
            attempts: vec![],
        }))
    );
    assert_eq!(server.requests().len(), 1);
}
