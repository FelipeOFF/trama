//! As falhas do Gemini: a classificação das respostas de erro, o erro no meio do stream e o
//! retry, contra o servidor local de teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::gemini::{MODEL, api_error, chunk, last, parts, usage_metadata};
use common::{Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason};
use trama_llm::{
    CancellationToken, EventStream, Failure, Gemini, Outcome, Provider, Request, RetryPolicy,
    StreamEvent,
};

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

fn ask_with(server: &TestServer, retry: RetryPolicy) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    Gemini::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(retry)
        .stream(request, CancellationToken::new())
}

#[tokio::test]
async fn an_unavailable_model_is_retried_and_the_new_attempt_replaces_the_failed_one() {
    let server = TestServer::start().await;
    server.reply(api_error(
        503,
        "UNAVAILABLE",
        "The model is overloaded. Please try again later.",
    ));
    server.reply(Reply::sse(last(
        "resp_2",
        json!([{ "text": "Voltei." }]),
        "STOP",
        usage_metadata(9, 2),
    )));

    let events = collect(ask_with(&server, fast())).await;

    let retries: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            StreamEvent::Retrying {
                attempt, failure, ..
            } => Some((*attempt, failure.status)),
            _ => None,
        })
        .collect();
    assert_eq!(retries, [(1, Some(503))]);
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(server.requests().len(), 2);
}

async fn failure_of(reply: Reply) -> Failure {
    let server = TestServer::start().await;
    server.reply(reply);
    let events = collect(ask_with(&server, RetryPolicy::never())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => match &end.outcome {
            Outcome::Failed(failure) => failure.clone(),
            outcome => panic!("o stream terminou sem falha: {outcome:?}"),
        },
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[tokio::test]
async fn an_error_response_fails_with_the_message_of_the_error_body() {
    let failure = failure_of(api_error(
        429,
        "RESOURCE_EXHAUSTED",
        "Resource has been exhausted (e.g. check quota).",
    ))
    .await;

    assert_eq!(
        failure,
        Failure::new(
            FailureCategory::RateLimited,
            Some(429),
            "Resource has been exhausted (e.g. check quota).",
        )
    );
    assert_eq!(
        failure.api_error(),
        "API Error: 429 Resource has been exhausted (e.g. check quota)."
    );
}

#[tokio::test]
async fn an_invalid_key_is_authentication_by_the_reason_or_by_the_message() {
    let invalid = "API key not valid. Please pass a valid API key.";
    let by_reason = Reply::json(
        400,
        json!({
            "error": {
                "code": 400,
                "message": "Chave recusada.",
                "status": "INVALID_ARGUMENT",
                "details": [{
                    "@type": "type.googleapis.com/google.rpc.ErrorInfo",
                    "reason": "API_KEY_INVALID",
                    "domain": "googleapis.com",
                }]
            }
        }),
    );
    let by_message = api_error(400, "INVALID_ARGUMENT", invalid);
    let unreadable = Reply::text(400, invalid);

    assert_eq!(
        failure_of(by_reason).await,
        Failure::new(
            FailureCategory::Authentication,
            Some(400),
            "Chave recusada."
        )
    );
    assert_eq!(
        failure_of(by_message).await,
        Failure::new(FailureCategory::Authentication, Some(400), invalid)
    );
    assert_eq!(
        failure_of(unreadable).await,
        Failure::new(FailureCategory::Authentication, Some(400), invalid)
    );
}

#[tokio::test]
async fn the_other_errors_follow_the_http_status_whatever_the_grpc_status() {
    use FailureCategory::*;
    let table = [
        (400, "INVALID_ARGUMENT", InvalidRequest),
        (400, "FAILED_PRECONDITION", InvalidRequest),
        (402, "RESOURCE_EXHAUSTED", BillingOrQuota),
        (403, "PERMISSION_DENIED", PermissionDenied),
        (404, "NOT_FOUND", NotFound),
        (408, "DEADLINE_EXCEEDED", Timeout),
        (409, "ABORTED", Conflict),
        (429, "RESOURCE_EXHAUSTED", RateLimited),
        (500, "INTERNAL", ServerError),
        (503, "UNAVAILABLE", Overloaded),
        (504, "DEADLINE_EXCEEDED", Timeout),
        (499, "CANCELLED", Unknown),
    ];
    for (code, status, expected) in table {
        let failure = failure_of(api_error(code, status, "Mensagem do Google.")).await;

        assert_eq!(
            failure,
            Failure::new(expected, Some(code), "Mensagem do Google."),
            "{code} {status}"
        );
    }
}

#[tokio::test]
async fn the_retry_after_header_is_kept_in_the_failure() {
    let reply = api_error(429, "RESOURCE_EXHAUSTED", "Quota exceeded.").header("retry-after", "7");

    let failure = failure_of(reply).await;

    assert_eq!(failure.category, FailureCategory::RateLimited);
    assert_eq!(failure.retry_after, Some(Duration::from_secs(7)));
}

#[tokio::test]
async fn an_error_in_the_middle_of_the_stream_fails_with_its_category_and_the_partial_reply() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        parts("resp_1", json!([{ "text": "Começo" }]))
            + &chunk(json!({
                "error": { "code": 503, "message": "The model is overloaded.", "status": "UNAVAILABLE" }
            })),
    ));

    let events = collect(ask_with(&server, RetryPolicy::never())).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Failed(Failure::new(
            FailureCategory::Overloaded,
            None,
            "The model is overloaded.",
        ))
    );
    assert_eq!(
        end.content,
        [trama_core::ContentBlock::Text {
            text: "Começo".to_owned()
        }]
    );
}
