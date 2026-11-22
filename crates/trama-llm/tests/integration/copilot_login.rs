//! O login do GitHub Copilot pelo device flow do GitHub (F18), com o GitHub simulado no servidor
//! local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use common::copilot::{
    credentials, device_code, device_code_with, endpoint, field, from_now, login, poll_error,
    stored, tokens,
};
use common::{Reply, TestServer};
use serde_json::json;
use trama_llm::CancellationToken;
use trama_llm::copilot::GitHub;
use trama_llm::credentials::{Credential, OAuthTokens, ProviderId};
use trama_llm::login::{Availability, DeviceCode, DevicePolling, LoginError, SignIn};

#[tokio::test]
async fn signing_in_shows_the_code_and_keeps_the_tokens_and_the_endpoint() {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(poll_error("authorization_pending"));
    server.reply(tokens("ghu_acesso", "ghr_renovacao", 28_800));
    server.reply(endpoint("https://api.individual.githubcopilot.com"));
    let (_dir, credentials) = credentials();
    let shown = Arc::new(Mutex::new(Vec::new()));
    let before = from_now(Duration::from_secs(28_800));

    let seen = shown.clone();
    let signed_in = login(&server, &credentials)
        .sign_in(
            move |code: &DeviceCode| seen.lock().unwrap().push(code.clone()),
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let after = from_now(Duration::from_secs(28_800));
    assert_eq!(signed_in, SignIn::SignedIn { account_id: None });
    let page = format!("{}/login/device", server.base_url());
    assert_eq!(
        *shown.lock().unwrap(),
        vec![DeviceCode {
            user_code: "WDJB-MJHT".to_owned(),
            verification_uri: page.clone(),
            verification_uri_complete: page,
            expires_in: Duration::from_secs(900),
        }]
    );
    let tokens = stored(&credentials);
    assert_eq!(tokens.refresh_token, "ghr_renovacao");
    assert_eq!(tokens.access_token.as_deref(), Some("ghu_acesso"));
    let expires_at = tokens.expires_at.expect("a expiração do token");
    assert!(
        before <= expires_at && expires_at <= after,
        "{expires_at:?}"
    );
    assert_eq!(
        tokens.api_url.as_deref(),
        Some("https://api.individual.githubcopilot.com")
    );
    assert_eq!(
        tokens.issuer_url.as_deref(),
        Some(server.base_url().as_str())
    );

    let requests = server.requests();
    let paths: Vec<_> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "/login/device/code",
            "/login/oauth/access_token",
            "/login/oauth/access_token",
            "/graphql",
        ]
    );
    let device = &requests[0];
    assert_eq!(device.method, "POST");
    assert_eq!(device.header("accept"), Some("application/json"));
    assert_eq!(
        field(device, "client_id").as_deref(),
        Some("6e3a0413e62d19d75ff1")
    );
    assert_eq!(
        field(device, "scope").as_deref(),
        Some("read:user offline_access")
    );
    let poll = &requests[1];
    assert_eq!(
        field(poll, "grant_type").as_deref(),
        Some("urn:ietf:params:oauth:grant-type:device_code")
    );
    assert_eq!(
        field(poll, "device_code").as_deref(),
        Some("codigo-do-dispositivo")
    );
    assert_eq!(
        field(poll, "client_id").as_deref(),
        Some("6e3a0413e62d19d75ff1")
    );
    assert_eq!(
        requests[3].header("authorization"),
        Some("Bearer ghu_acesso")
    );
}

/// O login que termina na resposta `error` do polling, sem guardar nada.
async fn refused_with(error: &str) -> LoginError {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(poll_error("authorization_pending"));
    server.reply(poll_error(error));
    let (_dir, credentials) = credentials();

    let refused = login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap_err();

    assert_eq!(credentials.get(&ProviderId::Copilot).unwrap(), None);
    refused
}

#[tokio::test]
async fn the_person_refusing_on_github_ends_the_login_as_denied() {
    let refused = refused_with("access_denied").await;

    assert!(matches!(refused, LoginError::Denied { .. }), "{refused:?}");
}

#[tokio::test]
async fn a_code_that_expires_before_the_authorization_ends_the_login_as_expired() {
    let refused = refused_with("expired_token").await;

    assert!(matches!(refused, LoginError::Expired { .. }), "{refused:?}");
}

#[tokio::test]
async fn polling_waits_at_least_a_second_even_when_github_asks_for_less() {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 0));
    server.reply(tokens("ghu_acesso", "ghr_renovacao", 28_800));
    server.reply(endpoint("https://api.githubcopilot.com"));
    let (_dir, credentials) = credentials();
    let started = Instant::now();

    login(&server, &credentials)
        .with_polling(DevicePolling::default())
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap();

    assert!(
        started.elapsed() >= Duration::from_secs(1),
        "{:?}",
        started.elapsed()
    );
}

#[tokio::test]
async fn a_code_whose_deadline_passes_while_waiting_ends_the_login_as_expired_without_polling() {
    let server = TestServer::start().await;
    server.reply(device_code_with(
        &format!("{}/login/device", server.base_url()),
        2,
        1,
    ));
    let (_dir, credentials) = credentials();

    let refused = login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap_err();

    assert!(matches!(refused, LoginError::Expired { .. }), "{refused:?}");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_verification_page_outside_github_leaves_the_login_unavailable_without_showing_the_code()
{
    let server = TestServer::start().await;
    server.reply(device_code_with(
        "https://github.example.com/login/device",
        1,
        900,
    ));
    let (_dir, credentials) = credentials();
    let shown = Arc::new(Mutex::new(0));

    let seen = shown.clone();
    let refused = login(&server, &credentials)
        .sign_in(
            move |_: &DeviceCode| *seen.lock().unwrap() += 1,
            CancellationToken::new(),
        )
        .await
        .unwrap_err();

    match refused {
        LoginError::Issuer { message, .. } => assert_eq!(
            message,
            "o GitHub mandou uma página de verificação inesperada: \
             https://github.example.com/login/device"
        ),
        other => panic!("o login não falhou pelo emissor: {other:?}"),
    }
    assert_eq!(*shown.lock().unwrap(), 0);
}

#[tokio::test]
async fn slow_down_adds_five_seconds_to_the_interval_and_cancelling_stops_the_wait() {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(poll_error("slow_down"));
    let (_dir, credentials) = credentials();
    let cancel = CancellationToken::new();
    let signing_in = tokio::spawn({
        let login = login(&server, &credentials);
        let cancel = cancel.clone();
        async move { login.sign_in(|_: &DeviceCode| {}, cancel).await }
    });

    // O primeiro poll volta com `slow_down`: o próximo, que viria 1 s depois, fica para 6 s.
    tokio::time::timeout(common::PATIENCE, async {
        while server.requests().len() < 2 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o primeiro poll não chegou");
    tokio::time::sleep(Duration::from_millis(1500)).await;
    let polls_while_waiting = server.requests().len();
    cancel.cancel();
    let cancelled = tokio::time::timeout(common::PATIENCE, signing_in)
        .await
        .expect("o cancelamento não parou a espera")
        .unwrap()
        .unwrap_err();

    assert_eq!(polls_while_waiting, 2);
    assert!(matches!(cancelled, LoginError::Cancelled), "{cancelled:?}");
    assert_eq!(credentials.get(&ProviderId::Copilot).unwrap(), None);
}

#[tokio::test]
async fn a_login_without_a_refresh_token_is_not_kept() {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(Reply::json(
        200,
        json!({ "access_token": "gho_sem_renovacao", "token_type": "bearer", "scope": "read:user" }),
    ));
    let (_dir, credentials) = credentials();

    let refused = login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap_err();

    assert!(
        matches!(refused, LoginError::NoRefreshToken { .. }),
        "{refused:?}"
    );
    assert_eq!(credentials.get(&ProviderId::Copilot).unwrap(), None);
    assert_eq!(server.requests().len(), 2);
}

#[tokio::test]
async fn github_refusing_the_client_leaves_the_login_unavailable_with_the_reason() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({
            "error": "device_flow_disabled",
            "error_description": "Device Flow must be explicitly enabled for this App",
        }),
    ));
    let (_dir, credentials) = credentials();
    let shown = Arc::new(Mutex::new(0));
    let login = login(&server, &credentials);

    let seen = shown.clone();
    let signed_in = login
        .sign_in(
            move |_: &DeviceCode| *seen.lock().unwrap() += 1,
            CancellationToken::new(),
        )
        .await
        .unwrap();

    let reason = "o GitHub Copilot recusou o cliente do Trama: Device Flow must be explicitly \
                  enabled for this App (device_flow_disabled)"
        .to_owned();
    assert_eq!(
        signed_in,
        SignIn::Unavailable {
            reason: reason.clone()
        }
    );
    assert_eq!(login.availability(), Availability::Unavailable { reason });
    assert_eq!(*shown.lock().unwrap(), 0);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_poll_refusing_the_client_leaves_the_login_unavailable_with_the_reason() {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(poll_error("incorrect_client_credentials"));
    let (_dir, credentials) = credentials();

    let signed_in = login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap();

    assert_eq!(
        signed_in,
        SignIn::Unavailable {
            reason: "o GitHub Copilot recusou o cliente do Trama: descrição de \
                     incorrect_client_credentials (incorrect_client_credentials)"
                .to_owned()
        }
    );
    assert_eq!(credentials.get(&ProviderId::Copilot).unwrap(), None);
}

#[tokio::test]
async fn a_device_code_refused_with_an_error_status_fails_with_the_status_and_the_body() {
    let server = TestServer::start().await;
    server.reply(Reply::text(404, "Not Found"));
    let (_dir, credentials) = credentials();

    let refused = login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap_err();

    match refused {
        LoginError::Issuer {
            status, message, ..
        } => {
            assert_eq!(status, Some(404));
            assert_eq!(message, "Not Found");
        }
        other => panic!("o login não falhou pelo emissor: {other:?}"),
    }
}

#[tokio::test]
async fn signing_out_erases_the_stored_login() {
    let server = TestServer::start().await;
    let (_dir, credentials) = credentials();
    credentials
        .set(
            &ProviderId::Copilot,
            Credential::OAuth(OAuthTokens::new("ghr_renovacao")),
        )
        .unwrap();
    credentials
        .set(&ProviderId::OpenAi, Credential::api_key("sk-guardada"))
        .unwrap();

    login(&server, &credentials).sign_out().await.unwrap();

    assert_eq!(credentials.get(&ProviderId::Copilot).unwrap(), None);
    assert_eq!(
        credentials.get(&ProviderId::OpenAi).unwrap(),
        Some(Credential::api_key("sk-guardada"))
    );
    assert!(server.requests().is_empty());
}

#[test]
fn a_github_enterprise_host_signs_in_on_its_site_and_asks_its_api_for_the_endpoint() {
    for host in [
        "octocorp.ghe.com",
        "https://octocorp.ghe.com",
        "https://octocorp.ghe.com/",
        " OctoCorp.ghe.com/login ",
    ] {
        let github = GitHub::enterprise(host);

        assert_eq!(github.web_url(), "https://octocorp.ghe.com", "{host}");
        assert_eq!(github.api_url(), "https://api.octocorp.ghe.com", "{host}");
    }
    assert_eq!(GitHub::dotcom().web_url(), "https://github.com");
    assert_eq!(GitHub::dotcom().api_url(), "https://api.github.com");
}

/// O endpoint guardado por um login em que o GraphQL respondeu `graphql`.
async fn endpoint_kept_after(graphql: Reply) -> Option<String> {
    let server = TestServer::start().await;
    server.reply(device_code(&server, 1));
    server.reply(tokens("ghu_acesso", "ghr_renovacao", 28_800));
    server.reply(graphql);
    let (_dir, credentials) = credentials();

    login(&server, &credentials)
        .sign_in(|_: &DeviceCode| {}, CancellationToken::new())
        .await
        .unwrap();

    stored(&credentials).api_url
}

#[tokio::test]
async fn without_an_endpoint_from_graphql_the_login_keeps_the_default_copilot_api() {
    let missing = endpoint_kept_after(Reply::json(
        200,
        json!({ "data": { "viewer": { "copilotEndpoints": null } } }),
    ))
    .await;
    let failed = endpoint_kept_after(Reply::text(502, "Bad Gateway")).await;
    let refused =
        endpoint_kept_after(Reply::json(401, json!({ "message": "Bad credentials" }))).await;

    for kept in [missing, failed, refused] {
        assert_eq!(kept.as_deref(), Some("https://api.githubcopilot.com"));
    }
}
