//! O provider Gemini com a chave resolvida nas credenciais, quando quem chama não passa chave.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::gemini::{MODEL, last, usage_metadata};
use common::{MemoryKey, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason};
use trama_llm::credentials::{Credential, Credentials, ProviderId};
use trama_llm::{CancellationToken, Failure, Gemini, Outcome, Provider, Request, StreamEvent};

fn short_answer() -> Reply {
    Reply::sse(last(
        "resp_1",
        json!([{ "text": "oi" }]),
        "STOP",
        usage_metadata(1, 1),
    ))
}

async fn ask(server: &TestServer, credentials: Credentials) -> Outcome {
    let provider = Gemini::from_credentials(Arc::new(credentials)).with_base_url(server.base_url());
    let request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[tokio::test]
async fn gemini_api_key_goes_ahead_of_the_stored_key() {
    let server = TestServer::start().await;
    server.reply(short_answer());
    server.reply(short_answer());
    let dir = tempfile::tempdir().unwrap();
    let stored = Credentials::new(dir.path(), MemoryKey::empty());
    stored
        .set(&ProviderId::Google, Credential::api_key("chave-guardada"))
        .unwrap();
    let from_env = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "GEMINI_API_KEY").then(|| "chave-do-ambiente".to_owned()));

    let completed = Outcome::Completed {
        stop: StopReason::EndTurn,
    };
    assert_eq!(ask(&server, stored).await, completed);
    assert_eq!(ask(&server, from_env).await, completed);

    let requests = server.requests();
    assert_eq!(requests[0].header("x-goog-api-key"), Some("chave-guardada"));
    assert_eq!(
        requests[1].header("x-goog-api-key"),
        Some("chave-do-ambiente")
    );
}

#[tokio::test]
async fn without_a_key_the_stream_fails_with_authentication_and_sends_nothing() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();

    let outcome = ask(&server, Credentials::new(dir.path(), MemoryKey::empty())).await;

    assert_eq!(
        outcome,
        Outcome::Failed(Failure::new(
            FailureCategory::Authentication,
            None,
            "nenhuma chave de API para Google Gemini: defina GEMINI_API_KEY ou guarde uma nas \
             credenciais do Trama",
        ))
    );
    assert!(server.requests().is_empty());
}
