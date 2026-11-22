//! O provider `OpenAI` com a credencial resolvida, quando quem chama não passa chave.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::openai::{MODEL, catalog, completed, created, usage_json};
use common::{MemoryKey, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role};
use trama_llm::credentials::{Credential, Credentials, ProviderId};
use trama_llm::{CancellationToken, OpenAi, Outcome, Provider, Request, StreamEvent};

fn short_answer() -> Reply {
    Reply::sse(created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1)))
}

async fn ask(server: &TestServer, provider: &OpenAi) -> Outcome {
    let request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?} ({server:?})"),
    }
}

/// O provider com a credencial resolvida, com a API e o catálogo do `ChatGPT` em `server`.
fn from(server: &TestServer, credentials: Credentials) -> OpenAi {
    OpenAi::from_credentials(Arc::new(credentials))
        .with_base_url(server.base_url())
        .with_catalog_url(server.base_url())
}

#[tokio::test]
async fn the_environment_variable_goes_ahead_of_the_stored_key_in_the_stream_the_listing_and_the_catalog()
 {
    let server = TestServer::start().await;
    server.reply(short_answer());
    server.reply(Reply::json(200, json!({ "object": "list", "data": [] })));
    server.reply(catalog(vec![]));
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "OPENAI_API_KEY").then(|| "sk-do-ambiente".to_owned()));
    credentials
        .set(&ProviderId::OpenAi, Credential::api_key("sk-guardada"))
        .unwrap();
    let provider = from(&server, credentials);

    ask(&server, &provider).await;
    provider.models().await.unwrap();

    let keys: Vec<_> = server
        .requests()
        .iter()
        .map(|request| request.header("authorization").map(str::to_owned))
        .collect();
    assert_eq!(
        keys,
        [
            Some("Bearer sk-do-ambiente".to_owned()),
            Some("Bearer sk-do-ambiente".to_owned()),
            Some("Bearer sk-do-ambiente".to_owned())
        ]
    );
}

#[tokio::test]
async fn the_stored_key_goes_in_the_request() {
    let server = TestServer::start().await;
    server.reply(short_answer());
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    credentials
        .set(&ProviderId::OpenAi, Credential::api_key("sk-guardada"))
        .unwrap();

    ask(&server, &from(&server, credentials)).await;

    assert_eq!(
        server.requests()[0].header("authorization"),
        Some("Bearer sk-guardada")
    );
}

#[tokio::test]
async fn without_a_key_the_turn_fails_on_authentication_without_a_request() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let provider = from(&server, Credentials::new(dir.path(), MemoryKey::empty()));

    let outcome = ask(&server, &provider).await;

    let Outcome::Failed(failure) = outcome else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.status, None);
    assert!(
        failure.message.contains("OPENAI_API_KEY"),
        "{}",
        failure.message
    );
    assert_eq!(
        provider.models().await.map_err(|failure| failure.category),
        Err(FailureCategory::Authentication)
    );
    assert!(server.requests().is_empty());
}
