//! O login do Grok com código de dispositivo (F18): o device flow no `auth.x.ai`, o polling e o
//! que fica guardado.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use common::login::{
    FAST_POLLING, credentials, device_code, grok_login, in_seconds, jwt, oauth_error, pending,
    stored, tokens,
};
use common::{Reply, TestServer};
use serde_json::json;
use trama_llm::CancellationToken;
use trama_llm::credentials::ProviderId;
use trama_llm::grok::{DEFAULT_CLIENT_ID, GrokLogin};
use trama_llm::login::{Availability, DeviceCode, DevicePolling, LoginError, SignIn};

/// Entra e devolve o código mostrado e o fim do login.
async fn sign_in(login: &GrokLogin) -> (Option<DeviceCode>, Result<SignIn, LoginError>) {
    let shown = Arc::new(Mutex::new(None));
    let ended = tokio::time::timeout(
        common::PATIENCE,
        login.sign_in(
            {
                let shown = shown.clone();
                move |code: &DeviceCode| *shown.lock().unwrap() = Some(code.clone())
            },
            CancellationToken::new(),
        ),
    )
    .await
    .expect("o login não terminou a tempo");
    let shown = shown.lock().unwrap().clone();
    (shown, ended)
}

#[tokio::test]
async fn signing_in_with_a_device_code_keeps_the_tokens_once_the_person_authorizes() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(pending());
    issuer.reply(pending());
    let access = jwt(json!({ "sub": "user-1" }));
    issuer.reply(tokens(&access, Some("rt-grok"), Some(3600)));
    let (_dir, credentials) = credentials();
    let earliest_expiry = in_seconds(3600);

    let (shown, ended) = sign_in(&grok_login(&issuer, &credentials)).await;

    assert_eq!(
        shown,
        Some(DeviceCode {
            user_code: "ABCD-1234".to_owned(),
            verification_uri: "https://accounts.x.ai/device".to_owned(),
            verification_uri_complete: "https://accounts.x.ai/device?user_code=ABCD-1234"
                .to_owned(),
            expires_in: Duration::from_secs(600),
        })
    );
    assert_eq!(ended.unwrap(), SignIn::SignedIn { account_id: None });
    let kept = stored(&credentials, &ProviderId::Grok);
    assert_eq!(kept.refresh_token, "rt-grok");
    assert_eq!(kept.access_token.as_deref(), Some(access.as_str()));
    assert_eq!(kept.issuer_url.as_deref(), Some(issuer.base_url().as_str()));
    let expires_at = kept.expires_at.unwrap();
    assert!(
        earliest_expiry <= expires_at && expires_at <= in_seconds(3600),
        "{expires_at:?}"
    );
}

#[tokio::test]
async fn the_device_code_and_the_polls_go_to_the_issuer_as_trama() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(pending());
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();

    sign_in(&grok_login(&issuer, &credentials)).await.1.unwrap();

    let requests = issuer.requests();
    let calls: Vec<_> = requests
        .iter()
        .map(|request| (request.method.as_str(), request.path.as_str()))
        .collect();
    assert_eq!(
        calls,
        [
            ("POST", "/oauth2/device/code"),
            ("POST", "/oauth2/token"),
            ("POST", "/oauth2/token")
        ]
    );
    assert_eq!(
        requests[0].form().into_iter().collect::<Vec<_>>(),
        [
            ("client_id".to_owned(), DEFAULT_CLIENT_ID.to_owned()),
            (
                "scope".to_owned(),
                "openid profile email offline_access grok-cli:access api:access".to_owned()
            ),
        ]
    );
    for poll in &requests[1..] {
        assert_eq!(
            poll.form().into_iter().collect::<Vec<_>>(),
            [
                ("client_id".to_owned(), DEFAULT_CLIENT_ID.to_owned()),
                ("device_code".to_owned(), "dc-1".to_owned()),
                (
                    "grant_type".to_owned(),
                    "urn:ietf:params:oauth:grant-type:device_code".to_owned()
                ),
            ]
        );
    }
    for request in &requests {
        assert_eq!(
            request.header("content-type"),
            Some("application/x-www-form-urlencoded")
        );
        let version = env!("CARGO_PKG_VERSION");
        assert_eq!(
            request.header("user-agent"),
            Some(format!("Trama/{version}").as_str())
        );
        assert_eq!(request.header("x-grok-client-version"), Some(version));
        assert_eq!(request.header("x-grok-client-surface"), Some("ui"));
    }
}

#[tokio::test]
async fn the_client_id_is_configurable() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();

    sign_in(&grok_login(&issuer, &credentials).with_client_id("trama-grok"))
        .await
        .1
        .unwrap();

    let ids: Vec<_> = issuer
        .requests()
        .iter()
        .map(|request| request.form()["client_id"].clone())
        .collect();
    assert_eq!(ids, ["trama-grok", "trama-grok"]);
}

#[tokio::test]
async fn without_a_complete_uri_the_code_goes_in_the_verification_uri() {
    let issuer = TestServer::start().await;
    issuer.reply(Reply::json(
        200,
        json!({
            "device_code": "dc-1", "user_code": "WXYZ-9876",
            "verification_uri": "https://accounts.x.ai/device", "expires_in": 600, "interval": 0
        }),
    ));
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();

    let (shown, _) = sign_in(&grok_login(&issuer, &credentials)).await;

    assert_eq!(
        shown.unwrap().verification_uri_complete,
        "https://accounts.x.ai/device?user_code=WXYZ-9876"
    );
}

/// As esperas entre os pedidos ao emissor, em ordem.
fn gaps(issuer: &TestServer) -> Vec<Duration> {
    let requests = issuer.requests();
    requests
        .windows(2)
        .map(|pair| pair[1].received_at - pair[0].received_at)
        .collect()
}

#[tokio::test]
async fn slow_down_lengthens_the_wait_for_that_poll_and_the_ones_after() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(oauth_error(400, "slow_down", "Polling too fast"));
    issuer.reply(pending());
    issuer.reply(pending());
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();

    sign_in(&grok_login(&issuer, &credentials)).await.1.unwrap();

    // O código, o slow_down (sem espera extra) e os três depois dele, com 100 ms a mais cada.
    let gaps = gaps(&issuer);
    assert_eq!(gaps.len(), 4);
    assert!(
        gaps[1..]
            .iter()
            .all(|gap| *gap >= FAST_POLLING.slow_down_step),
        "{gaps:?}"
    );
}

#[tokio::test]
async fn the_polls_wait_the_issuer_interval_and_never_less_than_the_minimum() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(1)));
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    sign_in(&grok_login(&issuer, &credentials)).await.1.unwrap();
    assert!(
        gaps(&issuer)[0] >= Duration::from_secs(1),
        "{:?}",
        gaps(&issuer)
    );

    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let floor = DevicePolling {
        minimum_interval: Duration::from_millis(150),
        ..FAST_POLLING
    };
    sign_in(&grok_login(&issuer, &credentials).with_polling(floor))
        .await
        .1
        .unwrap();
    assert!(
        gaps(&issuer)[0] >= Duration::from_millis(150),
        "{:?}",
        gaps(&issuer)
    );
}

#[tokio::test]
async fn the_person_refusing_or_the_code_expiring_end_the_login() {
    for (error, expected) in [
        (
            "access_denied",
            LoginError::Denied {
                provider: ProviderId::Grok,
            },
        ),
        (
            "expired_token",
            LoginError::Expired {
                provider: ProviderId::Grok,
            },
        ),
    ] {
        let issuer = TestServer::start().await;
        issuer.reply(device_code("ABCD-1234", 600, Some(0)));
        issuer.reply(pending());
        issuer.reply(oauth_error(400, error, "fim"));
        let (_dir, credentials) = credentials();

        let ended = sign_in(&grok_login(&issuer, &credentials)).await.1;

        assert_eq!(
            format!("{ended:?}"),
            format!("{:?}", Err::<SignIn, _>(expected)),
            "{error}"
        );
        assert!(credentials.get(&ProviderId::Grok).unwrap().is_none());
    }
}

#[tokio::test]
async fn the_code_running_out_before_authorization_ends_the_login_as_expired() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 1, Some(0)));
    let polling = DevicePolling {
        minimum_interval: Duration::from_millis(100),
        ..FAST_POLLING
    };
    for _ in 0..30 {
        issuer.reply(pending());
    }
    let (_dir, credentials) = credentials();

    let ended = sign_in(&grok_login(&issuer, &credentials).with_polling(polling))
        .await
        .1;

    assert!(
        matches!(
            ended,
            Err(LoginError::Expired {
                provider: ProviderId::Grok
            })
        ),
        "{ended:?}"
    );
}

#[tokio::test]
async fn an_issuer_that_refuses_the_client_makes_the_login_unavailable_with_the_reason() {
    let issuer = TestServer::start().await;
    issuer.reply(oauth_error(401, "invalid_client", "Client not allowed"));
    let (_dir, credentials) = credentials();
    let login = grok_login(&issuer, &credentials);

    let (shown, ended) = sign_in(&login).await;

    let reason =
        "o Grok recusou o cliente do Trama: Client not allowed (invalid_client)".to_owned();
    assert_eq!(shown, None);
    assert_eq!(
        ended.unwrap(),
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
    let (_, again) = sign_in(&login).await;
    assert_eq!(again.unwrap(), SignIn::Unavailable { reason });
    assert_eq!(
        issuer.requests().len(),
        1,
        "indisponível, o login não pede outro código"
    );
}

#[tokio::test]
async fn a_refusal_of_the_client_while_polling_also_makes_the_login_unavailable() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(oauth_error(
        400,
        "unauthorized_client",
        "Grok CLI is disabled",
    ));
    let (_dir, credentials) = credentials();

    let ended = sign_in(&grok_login(&issuer, &credentials)).await.1;

    assert_eq!(
        ended.unwrap(),
        SignIn::Unavailable {
            reason: "o Grok recusou o cliente do Trama: Grok CLI is disabled (unauthorized_client)"
                .to_owned()
        }
    );
}

#[tokio::test]
async fn an_issuer_without_a_refresh_token_fails_the_login_and_keeps_nothing() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(tokens("at-1", None, Some(3600)));
    let (_dir, credentials) = credentials();

    let ended = sign_in(&grok_login(&issuer, &credentials)).await.1;

    assert!(
        matches!(
            ended,
            Err(LoginError::NoRefreshToken {
                provider: ProviderId::Grok
            })
        ),
        "{ended:?}"
    );
    assert!(credentials.get(&ProviderId::Grok).unwrap().is_none());
}

#[tokio::test]
async fn cancelling_while_waiting_for_the_person_ends_the_login() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    for _ in 0..1000 {
        issuer.reply(pending());
    }
    let (_dir, credentials) = credentials();
    let cancel = CancellationToken::new();

    let ended = grok_login(&issuer, &credentials)
        .sign_in(
            {
                let cancel = cancel.clone();
                move |_: &DeviceCode| {
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(100)).await;
                        cancel.cancel();
                    });
                }
            },
            cancel.clone(),
        )
        .await;

    assert!(matches!(ended, Err(LoginError::Cancelled)), "{ended:?}");
}

#[tokio::test]
async fn signing_out_erases_the_stored_tokens() {
    let issuer = TestServer::start().await;
    issuer.reply(device_code("ABCD-1234", 600, Some(0)));
    issuer.reply(tokens("at-1", Some("rt-1"), Some(3600)));
    let (_dir, credentials) = credentials();
    let login = grok_login(&issuer, &credentials);
    sign_in(&login).await.1.unwrap();

    login.sign_out().await.unwrap();

    assert!(credentials.get(&ProviderId::Grok).unwrap().is_none());
}
