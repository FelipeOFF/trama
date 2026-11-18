//! O provider Grok no proxy do Grok pela Responses (F17, F18): os headers com a identidade do
//! Trama, só SSE, e a renovação do access token no emissor da xAI.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::anthropic::failed;
use common::login::{credentials, grok_login, signed_in, stored, tokens};
use common::openai::{
    MODEL, completed, created, in_thread, message_item, message_json, usage_json,
};
use common::{Piece, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, ThreadId};
use trama_llm::credentials::{Credentials, ProviderId};
use trama_llm::grok::{DEFAULT_CLIENT_ID, Grok};
use trama_llm::{CancellationToken, Outcome, Provider, Request, RetryPolicy, StreamEvent};

fn short_answer() -> String {
    created("resp_1")
        + &message_item(0, "msg_1", &["Oi"])
        + &completed(
            "resp_1",
            json!([message_json("msg_1", "Oi")]),
            usage_json(3, 0, 1),
        )
}

/// O provider do login, com o proxy no servidor de teste e sem retry.
fn provider(issuer: &TestServer, proxy: &TestServer, credentials: &Arc<Credentials>) -> Grok {
    grok_login(issuer, credentials)
        .provider()
        .with_base_url(proxy.base_url())
        .with_retry(RetryPolicy::never())
}

async fn outcome(provider: &Grok, request: Request) -> Outcome {
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        other => panic!("o stream não terminou com o fim: {other:?}"),
    }
}

#[tokio::test]
async fn a_turn_goes_to_the_grok_proxy_by_responses_with_the_trama_headers() {
    let issuer = TestServer::start().await;
    let proxy = TestServer::start().await;
    proxy.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::Grok, "at-grok", 3600, None);

    // Numa thread também: o WebSocket é só da OpenAI e do ChatGPT.
    let ended = outcome(
        &provider(&issuer, &proxy, &credentials),
        in_thread(ThreadId::new(), "oi"),
    )
    .await;

    assert!(matches!(ended, Outcome::Completed { .. }), "{ended:?}");
    assert!(issuer.requests().is_empty());
    let requests = proxy.requests();
    assert_eq!(requests.len(), 1);
    let turn = &requests[0];
    assert_eq!(
        (turn.method.as_str(), turn.path.as_str()),
        ("POST", "/responses")
    );
    let version = env!("CARGO_PKG_VERSION");
    for (name, value) in [
        ("authorization", "Bearer at-grok"),
        ("x-xai-token-auth", "xai-grok-cli"),
        ("x-grok-client-mode", "ui"),
        ("x-grok-client-version", version),
        ("x-grok-client-identifier", "trama"),
        ("user-agent", &format!("Trama/{version}")),
    ] {
        assert_eq!(turn.header(name), Some(value), "{name}");
    }
    let body = turn.json();
    assert_eq!(body["model"], json!(MODEL));
    assert_eq!(body["max_output_tokens"], json!(1024));
    assert_eq!(body["store"], json!(false));
}

#[tokio::test]
async fn an_access_token_close_to_expiring_is_renewed_at_the_xai_issuer() {
    let issuer = TestServer::start().await;
    let proxy = TestServer::start().await;
    issuer.reply(tokens("at-novo", Some("rt-novo"), Some(3600)));
    proxy.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::Grok, "at-velho", 100, None);

    outcome(
        &provider(&issuer, &proxy, &credentials),
        Request::new(MODEL, vec![message(Role::User, "oi")], 1024),
    )
    .await;

    let refresh = &issuer.requests()[0];
    assert_eq!(
        (refresh.method.as_str(), refresh.path.as_str()),
        ("POST", "/oauth2/token")
    );
    assert_eq!(
        refresh.form().into_iter().collect::<Vec<_>>(),
        [
            ("client_id".to_owned(), DEFAULT_CLIENT_ID.to_owned()),
            ("grant_type".to_owned(), "refresh_token".to_owned()),
            ("refresh_token".to_owned(), "rt-guardado".to_owned()),
        ]
    );
    assert_eq!(refresh.header("x-grok-client-surface"), Some("ui"));
    assert_eq!(
        proxy.requests()[0].header("authorization"),
        Some("Bearer at-novo")
    );
    let kept = stored(&credentials, &ProviderId::Grok);
    assert_eq!(kept.refresh_token, "rt-novo");
    assert_eq!(kept.access_token.as_deref(), Some("at-novo"));
}

#[tokio::test]
async fn two_providers_of_the_same_login_renew_the_token_once() {
    let issuer = TestServer::start().await;
    let proxy = TestServer::start().await;
    // A renovação demora, para os dois turnos pedirem o token enquanto ela não terminou.
    issuer.reply(
        tokens("at-1", Some("rt-1"), Some(3600)).then(Piece::Pause(Duration::from_millis(200))),
    );
    for _ in 0..2 {
        proxy.reply(Reply::sse(short_answer()));
    }
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::Grok, "at-velho", 0, None);
    let login = grok_login(&issuer, &credentials);
    let providers = [login.provider(), login.provider()].map(|provider| {
        provider
            .with_base_url(proxy.base_url())
            .with_retry(RetryPolicy::never())
    });

    let turns = providers.iter().map(|provider| {
        collect(provider.stream(
            Request::new(MODEL, vec![message(Role::User, "oi")], 1024),
            CancellationToken::new(),
        ))
    });
    futures_util::future::join_all(turns).await;

    assert_eq!(issuer.requests().len(), 1);
    assert!(
        proxy
            .requests()
            .iter()
            .all(|turn| turn.header("authorization") == Some("Bearer at-1"))
    );
}

#[tokio::test]
async fn without_a_login_the_turn_fails_with_authentication() {
    let issuer = TestServer::start().await;
    let proxy = TestServer::start().await;
    let (_dir, credentials) = credentials();

    let events = collect(provider(&issuer, &proxy, &credentials).stream(
        Request::new(MODEL, vec![message(Role::User, "oi")], 1024),
        CancellationToken::new(),
    ))
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.message, "nenhum login do Grok: entre com a conta");
    assert!(proxy.requests().is_empty());
}

#[tokio::test]
async fn the_catalog_is_not_available_yet_and_says_why() {
    let issuer = TestServer::start().await;
    let proxy = TestServer::start().await;
    let (_dir, credentials) = credentials();

    let listed = provider(&issuer, &proxy, &credentials).models().await;

    let failure = listed.unwrap_err();
    assert_eq!(failure.category, FailureCategory::Unknown);
    assert_eq!(
        failure.message,
        "o catálogo de modelos do Grok ainda não está disponível no Trama"
    );
    assert!(proxy.requests().is_empty());
}
