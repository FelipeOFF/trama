//! O provider ChatGPT no backend do Codex (F17, F18): os headers de conta e de thread, o corpo,
//! o WebSocket e a renovação do access token direto no emissor, com o cache de 300 s.

mod common;

use std::sync::Arc;

use common::anthropic::failed;
use common::login::{
    chatgpt_access, chatgpt_login, credentials, oauth_error, signed_in, stored, tokens,
};
use common::openai::{
    MODEL, completed, created, in_thread, message_item, message_json, usage_json,
};
use common::{Reply, TestServer, WsReply, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, ThreadId};
use trama_llm::chatgpt::{ChatGpt, DEFAULT_CLIENT_ID};
use trama_llm::credentials::{Credentials, ProviderId};
use trama_llm::{CancellationToken, Outcome, Provider, Request, RetryPolicy, StreamEvent};

/// Uma resposta curta da Responses.
fn short_answer() -> String {
    created("resp_1")
        + &message_item(0, "msg_1", &["Oi"])
        + &completed(
            "resp_1",
            json!([message_json("msg_1", "Oi")]),
            usage_json(3, 0, 1),
        )
}

/// O provider do login, com o backend no servidor de teste, sem WebSocket e sem retry.
fn provider(issuer: &TestServer, backend: &TestServer, credentials: &Arc<Credentials>) -> ChatGpt {
    chatgpt_login(issuer, credentials)
        .provider()
        .with_base_url(backend.base_url())
        .without_websocket()
        .with_retry(RetryPolicy::never())
}

/// Um request sem thread.
fn alone() -> Request {
    Request::new(MODEL, vec![message(Role::User, "oi")], 1024)
}

/// O fim do stream.
async fn outcome(provider: &ChatGpt, request: Request) -> Outcome {
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        other => panic!("o stream não terminou com o fim: {other:?}"),
    }
}

#[tokio::test]
async fn a_turn_goes_to_the_codex_backend_with_the_account_and_thread_headers() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(
        &credentials,
        &ProviderId::ChatGpt,
        "at-valido",
        3600,
        Some("acct-7"),
    );
    let thread = ThreadId::new();

    let ended = outcome(
        &provider(&issuer, &backend, &credentials),
        in_thread(thread, "oi"),
    )
    .await;

    assert!(matches!(ended, Outcome::Completed { .. }), "{ended:?}");
    assert!(
        issuer.requests().is_empty(),
        "o token válido não é renovado"
    );
    let requests = backend.requests();
    let turn = &requests[0];
    assert_eq!(
        (turn.method.as_str(), turn.path.as_str()),
        ("POST", "/responses")
    );
    let thread = thread.to_string();
    let version = env!("CARGO_PKG_VERSION");
    for (name, value) in [
        ("authorization", "Bearer at-valido"),
        ("chatgpt-account-id", "acct-7"),
        ("originator", "trama"),
        ("openai-beta", "responses=experimental"),
        ("session-id", thread.as_str()),
        ("thread-id", thread.as_str()),
        ("user-agent", &format!("Trama/{version}")),
    ] {
        assert_eq!(turn.header(name), Some(value), "{name}");
    }
}

#[tokio::test]
async fn without_a_thread_the_thread_headers_stay_out() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(
        &credentials,
        &ProviderId::ChatGpt,
        "at-valido",
        3600,
        Some("acct-7"),
    );

    outcome(&provider(&issuer, &backend, &credentials), alone()).await;

    let turn = &backend.requests()[0];
    assert_eq!(turn.header("session-id"), None);
    assert_eq!(turn.header("thread-id"), None);
    assert_eq!(turn.header("chatgpt-account-id"), Some("acct-7"));
}

#[tokio::test]
async fn the_codex_body_always_has_instructions_and_no_output_limit() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    backend.reply(Reply::sse(short_answer()));
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::ChatGpt, "at-valido", 3600, None);
    let provider = provider(&issuer, &backend, &credentials);
    let mut with_system = alone();
    with_system.system = Some("Seja breve.".to_owned());

    outcome(&provider, alone()).await;
    outcome(&provider, with_system).await;

    let bodies: Vec<_> = backend
        .requests()
        .iter()
        .map(|request| request.json())
        .collect();
    for body in &bodies {
        assert_eq!(body.get("max_output_tokens"), None, "{body}");
        assert_eq!(body["store"], json!(false));
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["model"], json!(MODEL));
    }
    assert_eq!(bodies[0]["instructions"], json!(""));
    assert_eq!(bodies[1]["instructions"], json!("Seja breve."));
}

#[tokio::test]
async fn in_a_thread_the_turn_goes_over_the_codex_websocket_with_the_same_headers() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    backend.websocket(WsReply::events(&short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(
        &credentials,
        &ProviderId::ChatGpt,
        "at-valido",
        3600,
        Some("acct-7"),
    );
    let provider = chatgpt_login(&issuer, &credentials)
        .provider()
        .with_base_url(backend.base_url())
        .with_websocket_url(backend.ws_url("/responses"))
        .with_env(|_| None)
        .with_retry(RetryPolicy::never());
    let thread = ThreadId::new();

    let ended = outcome(&provider, in_thread(thread, "oi")).await;

    assert!(matches!(ended, Outcome::Completed { .. }), "{ended:?}");
    let requests = backend.requests();
    assert_eq!(requests.len(), 1, "só o pedido de conexão, sem SSE");
    let upgrade = &requests[0];
    assert_eq!(
        (upgrade.method.as_str(), upgrade.path.as_str()),
        ("GET", "/responses")
    );
    let thread = thread.to_string();
    for (name, value) in [
        ("authorization", "Bearer at-valido"),
        ("chatgpt-account-id", "acct-7"),
        ("originator", "trama"),
        ("openai-beta", "responses=experimental"),
        ("session-id", thread.as_str()),
        ("thread-id", thread.as_str()),
    ] {
        assert_eq!(upgrade.header(name), Some(value), "{name}");
    }
}

#[tokio::test]
async fn an_access_token_close_to_expiring_is_renewed_at_the_issuer_before_the_turn() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    let renewed = chatgpt_access("acct-8");
    issuer.reply(tokens(&renewed, Some("rt-novo"), Some(3600)));
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(
        &credentials,
        &ProviderId::ChatGpt,
        "at-velho",
        200,
        Some("acct-7"),
    );

    outcome(&provider(&issuer, &backend, &credentials), alone()).await;

    let refresh = &issuer.requests()[0];
    assert_eq!(
        (refresh.method.as_str(), refresh.path.as_str()),
        ("POST", "/oauth/token")
    );
    assert_eq!(
        refresh.form().into_iter().collect::<Vec<_>>(),
        [
            ("client_id".to_owned(), DEFAULT_CLIENT_ID.to_owned()),
            ("grant_type".to_owned(), "refresh_token".to_owned()),
            ("refresh_token".to_owned(), "rt-guardado".to_owned()),
        ]
    );
    assert!(refresh.header("user-agent").unwrap().starts_with("Trama/"));
    let turn = &backend.requests()[0];
    assert_eq!(
        turn.header("authorization"),
        Some(format!("Bearer {renewed}").as_str())
    );
    assert_eq!(turn.header("chatgpt-account-id"), Some("acct-8"));
    let kept = stored(&credentials, &ProviderId::ChatGpt);
    assert_eq!(kept.refresh_token, "rt-novo");
    assert_eq!(kept.access_token.as_deref(), Some(renewed.as_str()));
    assert_eq!(kept.account_id.as_deref(), Some("acct-8"));
}

#[tokio::test]
async fn a_refresh_without_a_new_refresh_token_keeps_the_old_one_and_the_account() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    issuer.reply(tokens("at-sem-conta", None, Some(3600)));
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(
        &credentials,
        &ProviderId::ChatGpt,
        "at-velho",
        -10,
        Some("acct-7"),
    );

    outcome(&provider(&issuer, &backend, &credentials), alone()).await;

    let kept = stored(&credentials, &ProviderId::ChatGpt);
    assert_eq!(kept.refresh_token, "rt-guardado");
    assert_eq!(kept.access_token.as_deref(), Some("at-sem-conta"));
    assert_eq!(kept.account_id.as_deref(), Some("acct-7"));
}

/// Quantas renovações dois turnos seguidos pedem, com o token renovado valendo `expires_in`.
async fn refreshes_in_two_turns(expires_in: u64) -> usize {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    issuer.reply(tokens("at-1", Some("rt-1"), Some(expires_in)));
    issuer.reply(tokens("at-2", Some("rt-2"), Some(expires_in)));
    backend.reply(Reply::sse(short_answer()));
    backend.reply(Reply::sse(short_answer()));
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::ChatGpt, "at-velho", 0, None);
    let provider = provider(&issuer, &backend, &credentials);

    outcome(&provider, alone()).await;
    outcome(&provider, alone()).await;
    issuer.requests().len()
}

#[tokio::test]
async fn the_access_token_stays_cached_until_300_seconds_before_it_expires() {
    assert_eq!(refreshes_in_two_turns(3600).await, 1);
    assert_eq!(refreshes_in_two_turns(310).await, 1);
    assert_eq!(refreshes_in_two_turns(299).await, 2);
}

#[tokio::test]
async fn turns_at_the_same_time_renew_the_token_once() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    for _ in 0..3 {
        backend.reply(Reply::sse(short_answer()));
    }
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::ChatGpt, "at-velho", 0, None);
    let provider = provider(&issuer, &backend, &credentials);

    let turns: Vec<_> = (0..3)
        .map(|_| collect(provider.stream(alone(), CancellationToken::new())))
        .collect();
    futures_util::future::join_all(turns).await;

    assert_eq!(issuer.requests().len(), 1);
    assert!(
        backend
            .requests()
            .iter()
            .all(|turn| turn.header("authorization") == Some("Bearer at-1"))
    );
}

#[tokio::test]
async fn a_revoked_login_ends_the_turn_with_authentication_and_the_reason() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    issuer.reply(oauth_error(400, "invalid_grant", "Refresh token revoked"));
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::ChatGpt, "at-velho", 0, None);

    let events = collect(
        provider(&issuer, &backend, &credentials).stream(alone(), CancellationToken::new()),
    )
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.status, Some(400));
    assert_eq!(
        failure.message,
        "o login do ChatGPT expirou ou foi revogado; entre de novo: Refresh token revoked (invalid_grant)"
    );
    assert!(backend.requests().is_empty());
}

#[tokio::test]
async fn without_a_login_the_turn_fails_with_authentication() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    let (_dir, credentials) = credentials();
    signed_in(&credentials, &ProviderId::ChatGpt, "at-valido", 3600, None);
    let login = chatgpt_login(&issuer, &credentials);
    login.sign_out().unwrap();

    let events = collect(
        provider(&issuer, &backend, &credentials).stream(alone(), CancellationToken::new()),
    )
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(
        failure.message,
        "nenhum login do ChatGPT: entre com a conta"
    );
    assert!(backend.requests().is_empty());
    assert!(issuer.requests().is_empty());
}

#[tokio::test]
async fn the_catalog_is_not_available_yet_and_says_why() {
    let issuer = TestServer::start().await;
    let backend = TestServer::start().await;
    let (_dir, credentials) = credentials();

    let listed = provider(&issuer, &backend, &credentials).models().await;

    let failure = listed.unwrap_err();
    assert_eq!(failure.category, FailureCategory::Unknown);
    assert_eq!(
        failure.message,
        "o catálogo de modelos do ChatGPT ainda não está disponível no Trama"
    );
    assert!(backend.requests().is_empty());
}
