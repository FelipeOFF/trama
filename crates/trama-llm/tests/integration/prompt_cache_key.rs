//! O cache do prompt na Responses (J14, J34): a política do request põe no corpo a
//! `prompt_cache_key` da thread e do modelo, pelo SSE e pelo WebSocket, e o Copilot fica sem ela.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::copilot::{credentials, models, signed_in};
use common::openai::{
    MODEL, completed, created, in_thread, provider, usage_json, websocket_provider,
};
use common::{Heard, Reply, TestServer, WsReply, collect};
use serde_json::{Value, json};
use std::time::Duration;
use trama_core::{CacheTtl, FailureCategory, ThreadId};
use trama_llm::{CacheMode, CancellationToken, PromptCache, Provider, Request};

const fn cache(ttl: CacheTtl) -> PromptCache {
    PromptCache {
        ttl,
        mode: CacheMode::Top,
    }
}

fn answer() -> Reply {
    Reply::sse(created("resp_1") + &completed("resp_1", json!([]), usage_json(3, 0, 1)))
}

/// Os corpos que a Responses do servidor local recebeu para estes requests, na ordem.
async fn sent(requests: Vec<Request>) -> Vec<Value> {
    let server = TestServer::start().await;
    for request in requests {
        server.reply(answer());
        collect(provider(&server).stream(request, CancellationToken::new())).await;
    }
    server
        .requests()
        .iter()
        .map(common::Recorded::json)
        .collect()
}

/// Um request na thread, com o modelo e a política.
fn asked(thread: ThreadId, model: &str, policy: Option<PromptCache>) -> Request {
    let mut request = in_thread(thread, "Oi");
    model.clone_into(&mut request.model);
    request.prompt_cache = policy;
    request
}

#[tokio::test]
async fn the_policy_sends_the_key_of_the_thread_and_of_the_model_the_same_in_every_round() {
    let thread = ThreadId::new();
    let policy = Some(cache(CacheTtl::OneHour));

    let bodies = sent(vec![
        asked(thread, MODEL, policy),
        asked(thread, MODEL, policy),
    ])
    .await;

    let expected = format!("{thread}/{MODEL}");
    assert_eq!(bodies[0]["prompt_cache_key"], expected.as_str());
    assert_eq!(bodies[1]["prompt_cache_key"], expected.as_str());
}

#[tokio::test]
async fn five_minutes_and_one_hour_send_the_same_key_and_without_a_policy_the_body_has_none() {
    let thread = ThreadId::new();

    let bodies = sent(vec![
        asked(thread, MODEL, Some(cache(CacheTtl::FiveMinutes))),
        asked(thread, MODEL, Some(cache(CacheTtl::OneHour))),
        asked(thread, MODEL, None),
    ])
    .await;

    assert_eq!(bodies[0]["prompt_cache_key"], bodies[1]["prompt_cache_key"]);
    assert!(bodies[0]["prompt_cache_key"].is_string());
    assert_eq!(bodies[2].get("prompt_cache_key"), None, "{}", bodies[2]);
}

#[tokio::test]
async fn coming_back_to_a_model_sends_its_key_again() {
    let thread = ThreadId::new();
    let policy = Some(cache(CacheTtl::OneHour));

    let bodies = sent(vec![
        asked(thread, "gpt-6-astra", policy),
        asked(thread, "gpt-6-astra-mini", policy),
        asked(thread, "gpt-6-astra", policy),
    ])
    .await;

    assert_eq!(bodies[2]["prompt_cache_key"], bodies[0]["prompt_cache_key"]);
    assert_ne!(bodies[1]["prompt_cache_key"], bodies[0]["prompt_cache_key"]);
}

#[tokio::test]
async fn a_request_outside_a_thread_goes_without_a_key() {
    let mut request = Request::new(
        MODEL,
        vec![common::message(trama_core::Role::User, "Oi")],
        64,
    );
    request.prompt_cache = Some(cache(CacheTtl::OneHour));

    let bodies = sent(vec![request]).await;

    assert_eq!(bodies[0].get("prompt_cache_key"), None);
}

#[tokio::test]
async fn a_long_model_id_keeps_the_key_within_64_characters_and_one_per_model() {
    let thread = ThreadId::new();
    let policy = Some(cache(CacheTtl::OneHour));
    let long = "gpt-6-astra-codex-max-preview-2026-11-01";

    let bodies = sent(vec![
        asked(thread, long, policy),
        asked(thread, &format!("{long}-b"), policy),
    ])
    .await;

    let key = bodies[0]["prompt_cache_key"].as_str().unwrap();
    assert!(key.len() <= 64, "{key}");
    assert!(key.starts_with(&format!("{thread}/")), "{key}");
    assert_ne!(bodies[1]["prompt_cache_key"], bodies[0]["prompt_cache_key"]);
}

#[tokio::test]
async fn the_websocket_sends_the_same_key_in_the_response_create() {
    let server = TestServer::start().await;
    server.websocket(WsReply::events(
        &(created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1))),
    ));
    let thread = ThreadId::new();

    collect(websocket_provider(&server).stream(
        asked(thread, MODEL, Some(cache(CacheTtl::OneHour))),
        CancellationToken::new(),
    ))
    .await;

    let heard = server.heard();
    let Some((_, Heard::Message(create))) = heard.first() else {
        panic!("o WebSocket não recebeu o response.create: {heard:?}");
    };
    assert_eq!(create["type"], "response.create");
    assert_eq!(
        create["prompt_cache_key"],
        format!("{thread}/{MODEL}").as_str()
    );
}

#[tokio::test]
async fn a_refused_key_fails_as_any_other_error_without_a_new_attempt_without_it() {
    let server = TestServer::start().await;
    server.reply(common::openai::api_error(
        400,
        Some("invalid_request_error"),
        None,
        "prompt_cache_key is not supported",
    ));
    server.reply(answer());

    let events = collect(provider(&server).stream(
        asked(ThreadId::new(), MODEL, Some(cache(CacheTtl::OneHour))),
        CancellationToken::new(),
    ))
    .await;

    let (failure, _) = common::anthropic::failed(&events);
    assert_eq!(failure.category, FailureCategory::InvalidRequest);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn copilot_on_the_responses_goes_without_a_key_even_with_the_policy() {
    let server = TestServer::start().await;
    server.reply(models(vec![common::copilot::listed(
        "gpt-6-codex",
        &["/responses"],
    )]));
    server.reply(answer());
    let (_dir, credentials) = credentials();
    signed_in(
        &server,
        &credentials,
        "ghu_acesso",
        Duration::from_secs(3600),
    );

    let copilot = common::copilot::provider(&server, &credentials);
    collect(copilot.stream(
        asked(
            ThreadId::new(),
            "gpt-6-codex",
            Some(cache(CacheTtl::OneHour)),
        ),
        CancellationToken::new(),
    ))
    .await;

    let responses = server
        .requests()
        .into_iter()
        .find(|request| request.path == "/responses")
        .expect("o Copilot não recebeu o request");
    assert_eq!(responses.json().get("prompt_cache_key"), None);
}
