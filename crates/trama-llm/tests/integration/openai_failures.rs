//! As falhas da `OpenAI`: a classificação pelo `code`, depois pelo `type`, depois pelo status, como
//! na referência, nas respostas de erro e nos eventos de erro do stream (F08).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::failed;
use common::openai::{api_error, ask, created, event, message_item};
use common::{Ending, Reply, TestServer, collect};
use serde_json::json;
use trama_core::FailureCategory;
use trama_llm::Failure;

/// A falha que `reply` produz.
async fn failure_of(reply: Reply) -> Failure {
    let server = TestServer::start().await;
    server.reply(reply);
    let events = collect(ask(&server, "Oi")).await;
    failed(&events).0.clone()
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "A matriz de eventos e resultados fica junto da asserção que descreve o protocolo."
)]
async fn the_code_decides_first_then_the_type_then_the_status() {
    let prompt_too_long = FailureCategory::PromptTooLong { tokens: None };
    let cases = [
        // O `code` vence o `type` e o status.
        (
            429,
            Some("insufficient_quota"),
            Some("insufficient_quota"),
            FailureCategory::BillingOrQuota,
        ),
        (
            429,
            Some("requests"),
            Some("usage_limit_reached"),
            FailureCategory::BillingOrQuota,
        ),
        (
            429,
            Some("tokens"),
            Some("rate_limit_exceeded"),
            FailureCategory::RateLimited,
        ),
        (
            400,
            Some("invalid_request_error"),
            Some("context_length_exceeded"),
            prompt_too_long,
        ),
        (
            400,
            Some("invalid_request_error"),
            Some("request_too_large"),
            prompt_too_long,
        ),
        (
            400,
            Some("invalid_request_error"),
            Some("invalid_encrypted_content"),
            FailureCategory::InvalidEncryptedContent,
        ),
        (
            400,
            Some("invalid_request_error"),
            Some("invalid_prompt"),
            FailureCategory::ContentPolicy,
        ),
        (
            400,
            Some("invalid_request_error"),
            Some("cyber_policy"),
            FailureCategory::ContentPolicy,
        ),
        (
            402,
            None,
            Some("payment_required_error"),
            FailureCategory::BillingOrQuota,
        ),
        (
            402,
            None,
            Some("credit_balance_exhausted"),
            FailureCategory::BillingOrQuota,
        ),
        (
            429,
            None,
            Some("project_spend_limit_exceeded"),
            FailureCategory::BillingOrQuota,
        ),
        (
            429,
            None,
            Some("organization_spend_limit_exceeded"),
            FailureCategory::BillingOrQuota,
        ),
        (
            429,
            None,
            Some("organization_usage_limit_exceeded"),
            FailureCategory::BillingOrQuota,
        ),
        (
            500,
            None,
            Some("internal_server_error"),
            FailureCategory::ServerError,
        ),
        (
            503,
            None,
            Some("server_is_overloaded"),
            FailureCategory::Overloaded,
        ),
        (
            504,
            None,
            Some("request_timed_out"),
            FailureCategory::Timeout,
        ),
        // Sem `code` conhecido, o `type`.
        (
            401,
            Some("authentication_error"),
            Some("invalid_api_key"),
            FailureCategory::Authentication,
        ),
        (
            401,
            Some("invalid_request_error"),
            Some("invalid_api_key"),
            FailureCategory::InvalidRequest,
        ),
        (
            403,
            Some("permission_error"),
            None,
            FailureCategory::PermissionDenied,
        ),
        (
            404,
            Some("not_found_error"),
            Some("model_not_found"),
            FailureCategory::NotFound,
        ),
        (409, Some("conflict_error"), None, FailureCategory::Conflict),
        (
            429,
            Some("rate_limit_error"),
            None,
            FailureCategory::RateLimited,
        ),
        (408, Some("timeout_error"), None, FailureCategory::Timeout),
        (
            500,
            Some("server_error"),
            None,
            FailureCategory::ServerError,
        ),
        (500, Some("api_error"), None, FailureCategory::ServerError),
        (
            503,
            Some("overloaded_error"),
            None,
            FailureCategory::Overloaded,
        ),
        (503, Some("slow_down"), None, FailureCategory::Overloaded),
        (
            402,
            Some("billing_error"),
            None,
            FailureCategory::BillingOrQuota,
        ),
        // Sem `code` nem `type` conhecidos, o status.
        (
            400,
            Some("bizarro"),
            Some("bizarro"),
            FailureCategory::InvalidRequest,
        ),
        (401, None, None, FailureCategory::Authentication),
        (404, None, None, FailureCategory::NotFound),
        (429, None, None, FailureCategory::RateLimited),
        (502, None, None, FailureCategory::ServerError),
        (503, None, None, FailureCategory::Overloaded),
        (418, None, None, FailureCategory::Unknown),
    ];

    for (status, kind, code, expected) in cases {
        let failure = failure_of(api_error(status, kind, code, "explicação")).await;
        assert_eq!(failure.category, expected, "{status} {kind:?} {code:?}");
        assert_eq!(failure.status, Some(status), "{status} {kind:?} {code:?}");
        assert_eq!(failure.message, "explicação", "{status} {kind:?} {code:?}");
    }
}

#[tokio::test]
async fn a_body_without_the_error_shape_is_classified_by_the_status_with_the_body_as_message() {
    let failure = failure_of(Reply::text(502, "Bad Gateway")).await;

    assert_eq!(
        failure,
        Failure::new(FailureCategory::ServerError, Some(502), "Bad Gateway")
    );
    assert_eq!(failure.api_error(), "API Error: 502 Bad Gateway");
}

#[tokio::test]
async fn the_retry_after_of_an_error_response_is_kept() {
    let failure = failure_of(
        api_error(429, Some("tokens"), Some("rate_limit_exceeded"), "devagar")
            .header("retry-after", "7"),
    )
    .await;

    assert_eq!(failure.category, FailureCategory::RateLimited);
    assert_eq!(failure.retry_after, Some(Duration::from_secs(7)));
}

#[tokio::test]
async fn an_error_event_mid_stream_is_classified_by_its_code_without_status() {
    let body = created("resp_1")
        + &message_item(0, "msg_1", &["Meio"])
        + &event(json!({
            "type": "error",
            "code": "rate_limit_exceeded",
            "message": "Rate limit reached",
            "param": null
        }));
    let server = TestServer::start().await;
    server.reply(Reply::sse(body));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(
        *failure,
        Failure::new(FailureCategory::RateLimited, None, "Rate limit reached")
    );
    assert_eq!(end.content, [common::anthropic::text("Meio")]);
}

#[tokio::test]
async fn an_error_event_with_the_error_nested_is_classified_by_the_type() {
    let body = created("resp_1")
        + &event(json!({
            "type": "error",
            "error": { "type": "invalid_request_error", "code": null, "message": "Bad input" }
        }));

    let server = TestServer::start().await;
    server.reply(Reply::sse(body));
    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        *failed(&events).0,
        Failure::new(FailureCategory::InvalidRequest, None, "Bad input")
    );
}

#[tokio::test]
async fn a_failed_response_is_classified_by_its_error_or_is_unknown_without_one() {
    let failed_with = |error: serde_json::Value| {
        event(json!({
            "type": "response.failed",
            "response": {
                "id": "resp_1", "object": "response", "status": "failed", "error": error,
                "incomplete_details": null, "output": [], "usage": null
            }
        }))
    };
    let cases = [
        (
            failed_with(json!({ "code": "server_error", "message": "The model failed." })),
            Failure::new(FailureCategory::ServerError, None, "The model failed."),
        ),
        (
            failed_with(json!({ "code": "invalid_prompt", "message": "Flagged." })),
            Failure::new(FailureCategory::ContentPolicy, None, "Flagged."),
        ),
        (
            failed_with(json!(null)),
            Failure::new(
                FailureCategory::Unknown,
                None,
                "a resposta da OpenAI falhou sem dizer por quê",
            ),
        ),
    ];

    for (body, expected) in cases {
        let server = TestServer::start().await;
        server.reply(Reply::sse(created("resp_1") + &body));
        let events = collect(ask(&server, "Oi")).await;
        assert_eq!(*failed(&events).0, expected);
    }
}

#[tokio::test]
async fn a_body_cut_before_the_end_is_a_network_failure() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(created("resp_1") + &message_item(0, "msg_1", &["Meio"])).ending(Ending::Cut),
    );

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(failed(&events).0.category, FailureCategory::Network);
}

#[tokio::test]
async fn a_body_that_ends_without_the_end_of_the_response_is_a_network_failure() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1") + &message_item(0, "msg_1", &["Meio"]),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(end.content, [common::anthropic::text("Meio")]);
}

#[tokio::test]
async fn an_unreadable_event_is_an_internal_failure() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1") + "event: response.output_text.delta\ndata: {nada\n\n",
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(failed(&events).0.category, FailureCategory::Internal);
}
