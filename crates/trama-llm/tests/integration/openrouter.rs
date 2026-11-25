//! O `OpenRouter` pela Chat Completions: o endereço padrão, a chave em `Authorization: Bearer`, os
//! headers de identificação do Trama (F20) e o catálogo da listagem dele.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::anthropic::text;
use common::chat::{MODEL, content, done, finish, role};
use common::{MemoryKey, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason};
use trama_llm::credentials::{Credential, Credentials, ProviderId};
use trama_llm::{
    CancellationToken, Model, OpenRouter, Outcome, Provider, Request, RetryPolicy, StreamEnd,
    StreamEvent, openrouter,
};

fn provider(server: &TestServer, provider: OpenRouter) -> OpenRouter {
    provider
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

async fn end_of(provider: &OpenRouter) -> StreamEnd {
    let request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[test]
fn the_default_address_is_the_one_of_the_openrouter_api() {
    assert_eq!(openrouter::DEFAULT_BASE_URL, "https://openrouter.ai/api/v1");
}

#[tokio::test]
async fn a_turn_goes_to_the_chat_completions_with_the_key_and_the_identification_of_trama() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role() + &content("Oi") + &finish("stop") + &done(),
    ));
    let openrouter = provider(&server, OpenRouter::new("sk-or-v1-teste"));

    let end = end_of(&openrouter).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(end.content, [text("Oi")]);
    let request = &server.requests()[0];
    assert_eq!(request.path, "/chat/completions");
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk-or-v1-teste")
    );
    // Nenhum dado da conta nem do repositório sai no request (F31).
    assert_eq!(request.header("http-referer"), None);
    assert_eq!(request.header("x-openrouter-title"), Some("Trama"));
    assert_eq!(
        request.header("x-openrouter-categories"),
        Some("programming-app")
    );
    assert_eq!(request.json()["stream_options"]["include_usage"], true);
}

#[tokio::test]
async fn the_environment_variable_goes_ahead_of_the_stored_key() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(role() + &finish("stop") + &done()));
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "OPENROUTER_API_KEY").then(|| "sk-or-ambiente".to_owned()));
    credentials
        .set(
            &ProviderId::OpenRouter,
            Credential::api_key("sk-or-guardada"),
        )
        .unwrap();
    let openrouter = provider(&server, OpenRouter::from_credentials(Arc::new(credentials)));

    end_of(&openrouter).await;

    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("Bearer sk-or-ambiente")
    );
}

#[tokio::test]
async fn without_a_key_the_turn_fails_as_authentication_before_reaching_openrouter() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    let openrouter = provider(&server, OpenRouter::from_credentials(Arc::new(credentials)));

    let end = end_of(&openrouter).await;

    let Outcome::Failed(failure) = end.outcome else {
        panic!("o stream não falhou: {end:?}");
    };
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert!(
        failure.message.contains("OPENROUTER_API_KEY"),
        "{}",
        failure.message
    );
    assert!(server.requests().is_empty());
}

#[tokio::test]
async fn the_models_come_from_the_listing_with_the_name_the_window_and_the_output_limit() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({ "data": [
            {
                "id": "anthropic/claude-opus-5.5",
                "name": "Anthropic: Claude Opus 5.5",
                "context_length": 1_000_000,
                "top_provider": { "context_length": 1_000_000, "max_completion_tokens": 128_000 },
                "architecture": { "input_modalities": ["text", "image"] },
                "supported_parameters": ["tools", "reasoning"]
            },
            { "id": "openrouter/auto", "name": "Auto Router", "context_length": null, "top_provider": null },
            { "id": "text-only", "architecture": { "input_modalities": ["text"] } }
        ] }),
    ));
    let openrouter = provider(&server, OpenRouter::new("sk-or-v1-teste"));

    let models = openrouter.models().await.unwrap();

    assert_eq!(
        models,
        [
            Model {
                display_name: "Anthropic: Claude Opus 5.5".to_owned(),
                context_window: Some(1_000_000),
                max_output_tokens: Some(128_000),
                output_in_window: true,
                ..Model::new("anthropic/claude-opus-5.5")
            },
            Model {
                display_name: "Auto Router".to_owned(),
                output_in_window: true,
                ..Model::new("openrouter/auto")
            },
            Model {
                images: false,
                output_in_window: true,
                ..Model::new("text-only")
            },
        ]
    );
    let request = &server.requests()[0];
    assert_eq!(request.path, "/models");
    assert_eq!(
        request.header("authorization"),
        Some("Bearer sk-or-v1-teste")
    );
}
