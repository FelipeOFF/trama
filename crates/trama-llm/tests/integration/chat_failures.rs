//! As falhas na Chat Completions: a resposta de erro, classificada como na `OpenAI` (pelo `code`,
//! pelo `type` e pelo status), e o erro que chega no meio do stream (F08).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{failed, text};
use common::chat::{ask, content, data, role};
use common::openai::api_error;
use common::{Reply, TestServer, collect};
use serde_json::json;
use trama_core::FailureCategory;

#[tokio::test]
async fn an_error_response_is_classified_by_code_then_type_then_status() {
    let server = TestServer::start().await;
    let table = [
        (
            api_error(
                400,
                Some("invalid_request_error"),
                Some("context_length_exceeded"),
                "longo",
            ),
            FailureCategory::PromptTooLong { tokens: None },
        ),
        (
            api_error(401, Some("authentication_error"), None, "chave recusada"),
            FailureCategory::Authentication,
        ),
        // O OpenRouter manda o `code` como número: vale o status.
        (
            Reply::json(
                402,
                json!({ "error": { "code": 402, "message": "Insufficient credits" } }),
            ),
            FailureCategory::BillingOrQuota,
        ),
        (
            Reply::text(503, "Service Unavailable"),
            FailureCategory::Overloaded,
        ),
    ];
    for (reply, expected) in table {
        let status = reply.status;
        server.reply(reply);

        let events = collect(ask(&server, "Oi")).await;

        let (failure, _) = failed(&events);
        assert_eq!(failure.category, expected, "status {status}");
        assert_eq!(failure.status, Some(status));
    }
}

#[tokio::test]
async fn an_error_in_the_middle_of_the_stream_ends_with_its_failure_and_the_partial() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &content("Começo")
            + &data(json!({
                "error": { "code": 502, "message": "Upstream error", "metadata": {} }
            })),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::ServerError);
    assert_eq!(failure.status, Some(502));
    assert_eq!(failure.message, "Upstream error");
    assert_eq!(failure.api_error(), "API Error: 502 Upstream error");
    assert_eq!(end.content, [text("Começo")]);
}

#[tokio::test]
async fn an_error_with_the_openai_shape_in_the_middle_of_the_stream_uses_its_code() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &data(json!({
                "error": { "message": "Rate limit", "type": "rate_limit_error", "code": null }
            })),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::RateLimited);
    assert_eq!(failure.status, None);
}
