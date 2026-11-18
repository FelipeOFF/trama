//! As falhas da Anthropic: a classificação pelo status, pelo `error.type` e pela mensagem, e o
//! que a falha traz para o hook `StopFailure` (F08, F09).

mod common;

use std::time::Duration;

use common::{Ending, Reply, TestServer, Unopened, collect, collect_within, failed, message, sse};
use serde_json::json;
use trama_core::{FailureCategory, Role};
use trama_llm::{
    Anthropic, CancellationToken, EventStream, Provider, Request, RetryPolicy, StreamEvent,
};

const MODEL: &str = "claude-opus-5-5";

/// O provider sem retry: cada falha termina o stream.
fn provider(server: &TestServer) -> Anthropic {
    Anthropic::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

fn ask_stream(server: &TestServer) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    provider(server).stream(request, CancellationToken::new())
}

async fn ask(server: &TestServer) -> Vec<StreamEvent> {
    collect(ask_stream(server)).await
}

/// A categoria da falha que `reply` produz.
async fn category_of(reply: Reply) -> FailureCategory {
    let server = TestServer::start().await;
    server.reply(reply);
    let events = ask(&server).await;
    failed(&events).0.category
}

#[tokio::test]
async fn a_body_without_the_api_error_shape_is_classified_by_the_status() {
    let cases = [
        (400, "pedido torto", FailureCategory::InvalidRequest),
        (401, "sem chave", FailureCategory::Authentication),
        (402, "pague", FailureCategory::BillingOrQuota),
        (403, "proibido", FailureCategory::PermissionDenied),
        (404, "sumiu", FailureCategory::NotFound),
        (408, "demorou", FailureCategory::Timeout),
        (409, "conflito", FailureCategory::Conflict),
        (
            413,
            "grande demais",
            FailureCategory::PromptTooLong { tokens: None },
        ),
        (418, "sou um bule", FailureCategory::Unknown),
        (429, "devagar", FailureCategory::RateLimited),
        (500, "quebrou", FailureCategory::ServerError),
        (502, "gateway", FailureCategory::ServerError),
        (503, "indisponível", FailureCategory::Overloaded),
        (504, "gateway demorou", FailureCategory::Timeout),
        (529, "sobrecarga", FailureCategory::Overloaded),
        (451, "censurado", FailureCategory::Unknown),
    ];

    for (status, body, expected) in cases {
        assert_eq!(
            category_of(Reply::text(status, body)).await,
            expected,
            "{status}"
        );
    }
}

/// O corpo de erro da Messages API.
fn api_error(status: u16, error_type: &str, message: &str) -> Reply {
    Reply::json(
        status,
        json!({ "type": "error", "error": { "type": error_type, "message": message } }),
    )
}

#[tokio::test]
async fn the_error_type_of_the_body_decides_over_the_status() {
    let cases = [
        ("invalid_request_error", FailureCategory::InvalidRequest),
        ("authentication_error", FailureCategory::Authentication),
        ("billing_error", FailureCategory::BillingOrQuota),
        ("permission_error", FailureCategory::PermissionDenied),
        ("not_found_error", FailureCategory::NotFound),
        ("conflict_error", FailureCategory::Conflict),
        (
            "request_too_large",
            FailureCategory::PromptTooLong { tokens: None },
        ),
        ("rate_limit_error", FailureCategory::RateLimited),
        ("timeout_error", FailureCategory::Timeout),
        ("api_error", FailureCategory::ServerError),
        ("overloaded_error", FailureCategory::Overloaded),
        ("brand_new_error", FailureCategory::Unknown),
    ];

    for (error_type, expected) in cases {
        assert_eq!(
            category_of(api_error(500, error_type, "algo deu errado")).await,
            expected,
            "{error_type}"
        );
    }
}

#[tokio::test]
async fn the_message_refines_the_category_like_the_reference() {
    let too_long = |tokens| FailureCategory::PromptTooLong { tokens };
    let credit = "Your credit balance is too low to access the Anthropic API. \
                  Please go to Plans & Billing to upgrade or purchase credits.";
    let cases = [
        (
            api_error(
                400,
                "invalid_request_error",
                "prompt is too long: 208310 tokens > 200000 maximum",
            ),
            too_long(Some(208_310)),
        ),
        (
            api_error(413, "request_too_large", "prompt is too long: 5 tokens"),
            too_long(Some(5)),
        ),
        (
            api_error(400, "invalid_request_error", credit),
            FailureCategory::BillingOrQuota,
        ),
        // Sem o prefixo exato, ou sem o número, não há como saber que é o prompt.
        (
            api_error(400, "invalid_request_error", "Prompt is too long: 9 tokens"),
            FailureCategory::InvalidRequest,
        ),
        (
            api_error(
                400,
                "invalid_request_error",
                "prompt is too long: muitos tokens",
            ),
            FailureCategory::InvalidRequest,
        ),
        (
            api_error(400, "invalid_request_error", "Your credit balance is too"),
            FailureCategory::InvalidRequest,
        ),
        // Fora da forma de erro da API, a mensagem refina o status.
        (
            Reply::text(400, "prompt is too long: 77 tokens > 10 maximum"),
            too_long(Some(77)),
        ),
        (
            Reply::text(400, "this request exceeds the context window"),
            too_long(None),
        ),
        (
            Reply::text(400, "code: context_length_exceeded"),
            too_long(None),
        ),
        (
            Reply::json(
                400,
                json!({ "error": { "code": "invalid_encrypted_content", "message": "?" } }),
            ),
            FailureCategory::InvalidEncryptedContent,
        ),
        (
            Reply::json(400, json!({ "code": "invalid_encrypted_content" })),
            FailureCategory::InvalidEncryptedContent,
        ),
        (
            Reply::text(413, "prompt is too long: 9 tokens"),
            too_long(Some(9)),
        ),
    ];

    for (case, (reply, expected)) in cases.into_iter().enumerate() {
        assert_eq!(category_of(reply).await, expected, "caso {case}");
    }
}

#[tokio::test]
async fn a_529_is_overloaded_without_reading_the_body() {
    let server = TestServer::start().await;
    // O corpo nunca termina: se o adapter o lesse, o stream não acabaria.
    server.reply(api_error(529, "authentication_error", "chave inválida").ending(Ending::Hang));

    let events = collect_within(ask_stream(&server), Duration::from_secs(2)).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Overloaded);
    assert_eq!(failure.status, Some(529));
    assert!(!failure.message.contains("chave"), "{}", failure.message);
}

#[tokio::test]
async fn the_failure_brings_the_category_the_status_the_provider_message_and_the_api_error_text() {
    let server = TestServer::start().await;
    server.reply(api_error(401, "authentication_error", "invalid x-api-key"));

    let events = ask(&server).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.status, Some(401));
    assert_eq!(failure.message, "invalid x-api-key");
    assert_eq!(failure.api_error(), "API Error: 401 invalid x-api-key");
}

#[tokio::test]
async fn an_error_event_mid_stream_is_classified_by_its_type_without_status() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        sse(
            "message_start",
            json!({ "type": "message_start", "message": { "id": "msg_1" } }),
        ) + &sse(
            "error",
            json!({ "type": "error", "error": { "type": "overloaded_error", "message": "Overloaded" } }),
        ),
    ));

    let events = ask(&server).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Overloaded);
    assert_eq!(failure.status, None);
    assert_eq!(failure.message, "Overloaded");
    assert_eq!(failure.api_error(), "API Error: Overloaded");
}

#[tokio::test]
async fn a_connection_that_does_not_open_in_time_is_a_network_error() {
    let unopened = Unopened::start().await;
    let provider = Anthropic::new("chave-de-teste")
        .with_base_url(unopened.base_url())
        .with_retry(RetryPolicy::never())
        .with_connect_timeout(Duration::from_millis(300));
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);
    let started = std::time::Instant::now();

    let events = collect_within(
        provider.stream(request, CancellationToken::new()),
        Duration::from_secs(5),
    )
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert!(started.elapsed() >= Duration::from_millis(300));
}

#[tokio::test]
async fn the_catalog_and_the_token_count_classify_their_failures_the_same_way() {
    let server = TestServer::start().await;
    server.reply(api_error(401, "authentication_error", "invalid x-api-key"));
    server.reply(api_error(529, "authentication_error", "chave inválida").ending(Ending::Hang));
    let provider = provider(&server);
    let request = Request::new(MODEL, vec![message(Role::User, "Oi")], 1024);

    let listing = provider.models().await.unwrap_err();
    let count = provider.count_tokens(&request).await.unwrap_err();

    assert_eq!(listing.category, FailureCategory::Authentication);
    assert_eq!(listing.message, "invalid x-api-key");
    assert_eq!(count.category, FailureCategory::Overloaded);
    assert_eq!(count.status, Some(529));
}
