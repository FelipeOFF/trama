//! O provider Anthropic com a credencial resolvida, quando quem chama não passa chave.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::{MemoryKey, Reply, TestServer, collect, message, sse};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_llm::{Anthropic, CancellationToken, Failure, Outcome, Provider, Request, StreamEvent};

/// Uma resposta mínima da Messages API, só para o request ter a quem chegar.
fn short_answer() -> Reply {
    Reply::sse(
        sse(
            "message_start",
            json!({
                "type": "message_start",
                "message": {
                    "id": "msg_1", "type": "message", "role": "assistant", "content": [],
                    "model": "claude-opus-5-5", "stop_reason": null, "stop_sequence": null,
                    "usage": { "input_tokens": 1, "output_tokens": 1 }
                }
            }),
        ) + &sse(
            "message_delta",
            json!({
                "type": "message_delta",
                "delta": { "stop_reason": "end_turn", "stop_sequence": null },
                "usage": { "output_tokens": 1 }
            }),
        ) + &sse("message_stop", json!({ "type": "message_stop" })),
    )
}

async fn ask(server: &TestServer, credentials: Credentials) -> Outcome {
    let provider =
        Anthropic::from_credentials(Arc::new(credentials)).with_base_url(server.base_url());
    let request = Request::new("claude-opus-5-5", vec![message(Role::User, "oi")], 64);
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[tokio::test]
async fn the_stored_key_goes_in_the_request() {
    let server = TestServer::start().await;
    server.reply(short_answer());
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();

    let outcome = ask(&server, credentials).await;

    assert_eq!(
        outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].header("x-api-key"), Some("sk-ant-guardada"));
}

#[tokio::test]
async fn the_environment_variable_goes_ahead_of_the_stored_key() {
    let server = TestServer::start().await;
    server.reply(short_answer());
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "ANTHROPIC_API_KEY").then(|| "sk-ant-do-ambiente".to_owned()));
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();

    ask(&server, credentials).await;

    assert_eq!(
        server.requests()[0].header("x-api-key"),
        Some("sk-ant-do-ambiente")
    );
}

#[tokio::test]
async fn without_a_key_the_turn_fails_on_authentication_without_a_request() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let outcome = ask(&server, Credentials::new(dir.path(), MemoryKey::empty())).await;

    let Outcome::Failed(Failure {
        category,
        status,
        message,
        ..
    }) = outcome
    else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(category, FailureCategory::Authentication);
    assert_eq!(status, None);
    assert!(message.contains("ANTHROPIC_API_KEY"), "{message}");
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn settings_that_do_not_decrypt_fail_on_authentication_with_the_reason() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    Credentials::new(dir.path(), MemoryKey::with([1; 32]))
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();

    let outcome = ask(
        &server,
        Credentials::new(dir.path(), MemoryKey::with([2; 32])),
    )
    .await;

    let Outcome::Failed(failure) = outcome else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert!(
        failure.message.contains("não decifram"),
        "{}",
        failure.message
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn a_subscription_login_is_not_an_anthropic_key() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::OAuth(OAuthTokens::new("rt")),
        )
        .unwrap();

    let outcome = ask(&server, credentials).await;

    let Outcome::Failed(failure) = outcome else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn the_model_list_and_the_token_count_use_the_resolved_key_too() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({ "data": [], "has_more": false, "last_id": null }),
    ));
    server.reply(Reply::json(200, json!({ "input_tokens": 7 })));
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(
            &ProviderId::Anthropic,
            Credential::api_key("sk-ant-guardada"),
        )
        .unwrap();
    let provider =
        Anthropic::from_credentials(Arc::new(credentials)).with_base_url(server.base_url());

    provider.models().await.unwrap();
    let tokens = provider
        .count_tokens(&Request::new(
            "claude-opus-5-5",
            vec![message(Role::User, "oi")],
            64,
        ))
        .await
        .unwrap();

    assert_eq!(tokens, 7);
    let requests = server.requests();
    let keys: Vec<_> = requests
        .iter()
        .map(|request| request.header("x-api-key"))
        .collect();
    assert_eq!(keys, [Some("sk-ant-guardada"); 2]);
}

#[tokio::test]
async fn without_a_key_the_model_list_fails_without_a_request() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let provider =
        Anthropic::from_credentials(Arc::new(Credentials::new(dir.path(), MemoryKey::empty())))
            .with_base_url(server.base_url());

    let failure = provider.models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Authentication);
    assert!(server.requests().is_empty());
}
