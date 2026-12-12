//! O login do `ChatGPT` pelo navegador (F18): OAuth com PKCE, o callback local em
//! `localhost:1455` com reserva na 1457, a troca do code no emissor e o que fica guardado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::TestServer;
use common::login::{
    PendingLogin, chatgpt_access, chatgpt_login, credentials, free_port, get, in_seconds,
    oauth_error, stored, tokens,
};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use trama_llm::CancellationToken;
use trama_llm::chatgpt::{ChatGptLogin, DEFAULT_CLIENT_ID};
use trama_llm::credentials::ProviderId;
use trama_llm::login::{Availability, LoginError, SignIn};

/// Entra com o code `code-1` e o `state` pedido, e devolve o login terminado.
async fn complete(pending: PendingLogin) -> Result<SignIn, LoginError> {
    let state = pending.param("state");
    pending
        .redirect(&[("code", "code-1"), ("state", &state)])
        .await;
    pending.finish().await
}

#[tokio::test]
async fn signing_in_through_the_browser_keeps_the_tokens_with_the_account_from_the_jwt() {
    let issuer = TestServer::start().await;
    let access = chatgpt_access("acct-42");
    issuer.reply(tokens(&access, Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);
    let earliest_expiry = in_seconds(3600);

    let pending = PendingLogin::start(&login).await;
    let state = pending.param("state");
    let (status, page) = pending
        .redirect(&[("code", "code-1"), ("state", &state)])
        .await;
    let signed_in = pending.finish().await.unwrap();

    assert_eq!(status, 200, "{page}");
    assert_eq!(
        signed_in,
        SignIn::SignedIn {
            account_id: Some("acct-42".to_owned())
        }
    );
    let kept = stored(&credentials, &ProviderId::ChatGpt);
    assert_eq!(kept.refresh_token, "rt-1");
    assert_eq!(kept.access_token.as_deref(), Some(access.as_str()));
    assert_eq!(kept.account_id.as_deref(), Some("acct-42"));
    assert_eq!(kept.issuer_url.as_deref(), Some(issuer.base_url().as_str()));
    let expires_at = kept.expires_at.unwrap();
    assert!(
        earliest_expiry <= expires_at && expires_at <= in_seconds(3600),
        "{expires_at:?}"
    );
}

#[tokio::test]
async fn the_login_error_keeps_the_authorization_code_out_of_the_diagnostic() {
    let issuer = TestServer::start().await;
    issuer.reply(oauth_error(
        400,
        "invalid_grant",
        "Authorization rejected for code-1",
    ));
    let (_dir, credentials) = credentials();

    let pending = PendingLogin::start(&chatgpt_login(&issuer, &credentials)).await;
    let error = complete(pending).await.unwrap_err();

    assert!(error.to_string().contains("invalid_grant"), "{error}");
    assert!(!error.to_string().contains("code-1"), "{error}");
}

#[tokio::test]
async fn the_authorize_page_asks_for_a_s256_challenge_and_a_random_state_as_trama() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let first = PendingLogin::start(&login).await;
    let port = first.callback_port();
    let params = first.params();
    let mut url = first.authorize.clone();
    url.set_query(None);

    assert_eq!(
        url.as_str(),
        format!("{}/oauth/authorize", issuer.base_url())
    );
    let fixed: Vec<(&str, &str)> = params
        .iter()
        .filter(|(name, _)| !["code_challenge", "state"].contains(&name.as_str()))
        .map(|(name, value)| (name.as_str(), value.as_str()))
        .collect();
    let redirect_uri = format!("http://localhost:{port}/auth/callback");
    assert_eq!(
        fixed,
        [
            ("client_id", DEFAULT_CLIENT_ID),
            ("code_challenge_method", "S256"),
            ("codex_cli_simplified_flow", "true"),
            ("id_token_add_organizations", "true"),
            ("originator", "trama"),
            ("redirect_uri", redirect_uri.as_str()),
            ("response_type", "code"),
            ("scope", "openid profile email offline_access"),
        ]
    );
    let state = &params["state"];
    assert_eq!(state.len(), 32, "{state}");
    assert!(state.chars().all(|c| c.is_ascii_hexdigit()), "{state}");
    // Um login novo sorteia outro state e outro challenge.
    drop(first);
    let second = PendingLogin::start(&login.clone().with_callback_ports([free_port()])).await;
    assert_ne!(second.param("state"), *state);
    assert_ne!(second.param("code_challenge"), params["code_challenge"]);
}

#[tokio::test]
async fn the_code_is_exchanged_at_the_issuer_with_the_verifier_of_the_challenge() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-1"), Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let pending = PendingLogin::start(&login).await;
    let challenge = pending.param("code_challenge");
    let redirect_uri = pending.param("redirect_uri");
    complete(pending).await.unwrap();

    let requests = issuer.requests();
    assert_eq!(requests.len(), 1);
    let exchange = &requests[0];
    assert_eq!(
        (exchange.method.as_str(), exchange.path.as_str()),
        ("POST", "/oauth/token")
    );
    assert_eq!(
        exchange.header("content-type"),
        Some("application/x-www-form-urlencoded")
    );
    assert!(
        exchange.header("user-agent").unwrap().starts_with("Trama/"),
        "{:?}",
        exchange.header("user-agent")
    );
    let mut form = exchange.form();
    let verifier = form.remove("code_verifier").unwrap();
    assert_eq!(
        form.into_iter().collect::<Vec<_>>(),
        [
            ("client_id".to_owned(), DEFAULT_CLIENT_ID.to_owned()),
            ("code".to_owned(), "code-1".to_owned()),
            ("grant_type".to_owned(), "authorization_code".to_owned()),
            ("redirect_uri".to_owned(), redirect_uri),
        ]
    );
    // RFC 7636: 32 bytes em base64 sem padding são 43 caracteres, e o S256 é o base64 do SHA-256.
    assert_eq!(verifier.len(), 43, "{verifier}");
    assert!(
        verifier
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'),
        "{verifier}"
    );
    assert_eq!(
        URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes())),
        challenge
    );
}

#[tokio::test]
async fn the_client_id_is_configurable() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-1"), Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials).with_client_id("app_trama");

    let pending = PendingLogin::start(&login).await;
    let authorized_for = pending.param("client_id");
    complete(pending).await.unwrap();

    assert_eq!(authorized_for, "app_trama");
    assert_eq!(issuer.requests()[0].form()["client_id"], "app_trama");
}

#[tokio::test]
async fn a_different_state_aborts_the_login_without_exchanging_the_code() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let pending = PendingLogin::start(&login).await;
    let (status, _) = pending
        .redirect(&[
            ("code", "code-1"),
            ("state", "0123456789abcdef0123456789abcdef"),
        ])
        .await;
    let ended = pending.finish().await;

    assert_eq!(status, 400);
    assert!(matches!(ended, Err(LoginError::StateMismatch)), "{ended:?}");
    assert!(issuer.requests().is_empty());
    assert!(credentials.get(&ProviderId::ChatGpt).unwrap().is_none());
}

#[tokio::test]
async fn a_busy_port_is_asked_to_cancel_and_the_login_falls_back_to_the_reserve_port() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    // Um servidor que não é um login do Trama: responde 404 e não solta a porta.
    let holder = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let busy = holder.local_addr().unwrap().port();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let holding = tokio::spawn({
        let heard = heard.clone();
        async move {
            while let Ok((mut socket, _)) = holder.accept().await {
                let mut request = [0; 1024];
                let read = socket.read(&mut request).await.unwrap_or(0);
                let line = String::from_utf8_lossy(&request[..read]);
                heard
                    .lock()
                    .unwrap()
                    .push(line.lines().next().unwrap_or_default().to_owned());
                let _ = socket
                    .write_all(b"HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\n\r\n")
                    .await;
            }
        }
    });
    let reserve = free_port();
    let login = ChatGptLogin::new(credentials)
        .with_issuer(issuer.base_url())
        .with_callback_ports([busy, reserve]);

    let pending = PendingLogin::start(&login).await;

    assert_eq!(pending.callback_port(), reserve);
    let heard = heard.lock().unwrap().clone();
    assert_eq!(heard.len(), 10, "{heard:?}");
    assert!(
        heard.iter().all(|line| line == "GET /cancel HTTP/1.1"),
        "{heard:?}"
    );
    holding.abort();
}

#[tokio::test]
async fn a_new_login_cancels_the_previous_one_that_holds_the_port() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-1"), Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let port = free_port();
    let login = chatgpt_login(&issuer, &credentials).with_callback_ports([port]);

    let previous = PendingLogin::start(&login).await;
    let next = PendingLogin::start(&login).await;

    assert!(
        matches!(previous.finish().await, Err(LoginError::Cancelled)),
        "o login anterior devia terminar cancelado"
    );
    assert_eq!(next.callback_port(), port);
    assert!(matches!(complete(next).await, Ok(SignIn::SignedIn { .. })));
}

#[tokio::test]
async fn the_local_server_cancels_the_login_on_get_cancel() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let pending = PendingLogin::start(&login).await;
    let (status, _) = get(&format!(
        "http://127.0.0.1:{}/cancel",
        pending.callback_port()
    ))
    .await;

    assert_eq!(status, 200);
    assert!(matches!(pending.finish().await, Err(LoginError::Cancelled)));
}

#[tokio::test]
async fn cancelling_ends_the_login_and_frees_the_port() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);
    let cancel = CancellationToken::new();

    let pending = PendingLogin::start_with(&login, cancel.clone()).await;
    let port = pending.callback_port();
    cancel.cancel();

    assert!(matches!(pending.finish().await, Err(LoginError::Cancelled)));
    std::net::TcpListener::bind(("127.0.0.1", port)).expect("a porta do login devia estar livre");
}

#[tokio::test]
async fn an_issuer_without_a_refresh_token_fails_the_login_and_keeps_nothing() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-1"), None, Some(3600)));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let ended = complete(PendingLogin::start(&login).await).await;

    assert!(
        matches!(
            ended,
            Err(LoginError::NoRefreshToken {
                provider: ProviderId::ChatGpt
            })
        ),
        "{ended:?}"
    );
    assert!(credentials.get(&ProviderId::ChatGpt).unwrap().is_none());
}

#[tokio::test]
async fn an_issuer_that_refuses_the_client_makes_the_login_unavailable_with_the_reason() {
    let issuer = TestServer::start().await;
    issuer.reply(oauth_error(401, "invalid_client", "Unknown client"));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let ended = complete(PendingLogin::start(&login).await).await.unwrap();

    let reason = "o ChatGPT recusou o cliente do Trama: Unknown client (invalid_client)".to_owned();
    assert_eq!(
        ended,
        SignIn::Unavailable {
            reason: reason.clone()
        }
    );
    assert_eq!(
        login.availability(),
        Availability::Unavailable {
            reason: reason.clone()
        }
    );
    // Enquanto indisponível, o login não abre o navegador.
    let opened = AtomicBool::new(false);
    let again = login
        .sign_in(
            |_: &str| opened.store(true, Ordering::SeqCst),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert_eq!(again, SignIn::Unavailable { reason });
    assert!(!opened.load(Ordering::SeqCst));
    assert_eq!(
        login.with_client_id("app_trama").availability(),
        Availability::Available
    );
    assert!(credentials.get(&ProviderId::ChatGpt).unwrap().is_none());
}

#[tokio::test]
async fn the_authorize_page_refusing_the_client_also_makes_the_login_unavailable() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let pending = PendingLogin::start(&login).await;
    let state = pending.param("state");
    pending
        .redirect(&[("error", "unauthorized_client"), ("state", &state)])
        .await;
    let ended = pending.finish().await.unwrap();

    assert_eq!(
        ended,
        SignIn::Unavailable {
            reason: "o ChatGPT recusou o cliente do Trama: unauthorized_client".to_owned()
        }
    );
    assert!(issuer.requests().is_empty());
}

#[tokio::test]
async fn the_person_refusing_access_ends_the_login_as_denied() {
    let issuer = TestServer::start().await;
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);

    let pending = PendingLogin::start(&login).await;
    let state = pending.param("state");
    let (status, _) = pending
        .redirect(&[
            ("error", "access_denied"),
            ("error_description", "The user denied access"),
            ("state", &state),
        ])
        .await;
    let ended = pending.finish().await;

    assert_eq!(status, 200);
    assert!(
        matches!(
            ended,
            Err(LoginError::Denied {
                provider: ProviderId::ChatGpt
            })
        ),
        "{ended:?}"
    );
    assert_eq!(login.availability(), Availability::Available);
}

#[tokio::test]
async fn signing_out_erases_the_stored_tokens() {
    let issuer = TestServer::start().await;
    issuer.reply(tokens(&chatgpt_access("acct-1"), Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let login = chatgpt_login(&issuer, &credentials);
    complete(PendingLogin::start(&login).await).await.unwrap();

    login.sign_out().await.unwrap();

    assert!(credentials.get(&ProviderId::ChatGpt).unwrap().is_none());
}
