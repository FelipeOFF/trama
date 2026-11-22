//! Os logins e os turnos reais do `ChatGPT` e do Grok, desligados por padrão (F16).
//!
//! Os de login abrem o fluxo de verdade e gravam o login nas credenciais da pessoa (`~/.trama/`):
//!
//! ```sh
//! cargo test -p trama-llm --test integration -- --ignored --nocapture subscription_real::chatgpt_sign_in
//! cargo test -p trama-llm --test integration -- --ignored --nocapture subscription_real::grok_sign_in
//! ```
//!
//! Os de turno usam o login já guardado; `CHATGPT_MODEL` e `GROK_MODEL` trocam o modelo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::{PATIENCE, collect_within, message};
use trama_core::Role;
use trama_llm::chatgpt::ChatGptLogin;
use trama_llm::credentials::Credentials;
use trama_llm::grok::GrokLogin;
use trama_llm::login::{DeviceCode, SignIn};
use trama_llm::{CancellationToken, Outcome, Provider, Request, StreamEvent};

fn credentials() -> Arc<Credentials> {
    Arc::new(Credentials::for_user().expect("sem pasta home"))
}

async fn answers(provider: &dyn Provider, model: String) {
    let request = Request::new(model, vec![message(Role::User, "Responda só: ok")], 64);
    let events = collect_within(
        provider.stream(request, CancellationToken::new()),
        PATIENCE * 6,
    )
    .await;
    match events.last() {
        Some(StreamEvent::End(end)) => assert!(
            matches!(end.outcome, Outcome::Completed { .. }),
            "{:?}",
            end.outcome
        ),
        other => panic!("o stream não terminou com o fim: {other:?}"),
    }
}

#[tokio::test]
#[ignore = "abre o login de verdade no navegador e grava o login em ~/.trama"]
async fn chatgpt_sign_in() {
    let login = ChatGptLogin::new(credentials());
    let signed_in = login
        .sign_in(
            |url: &str| eprintln!("Abra no navegador: {url}"),
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(signed_in, SignIn::SignedIn { .. }),
        "{signed_in:?}"
    );
}

#[tokio::test]
#[ignore = "pede um código de dispositivo de verdade e grava o login em ~/.trama"]
async fn grok_sign_in() {
    let login = GrokLogin::new(credentials());
    let signed_in = login
        .sign_in(
            |code: &DeviceCode| {
                eprintln!(
                    "Abra {} e confirme o código {}",
                    code.verification_uri_complete, code.user_code
                );
            },
            CancellationToken::new(),
        )
        .await
        .unwrap();
    assert!(
        matches!(signed_in, SignIn::SignedIn { .. }),
        "{signed_in:?}"
    );
}

#[tokio::test]
#[ignore = "usa o login do ChatGPT guardado em ~/.trama"]
async fn the_real_chatgpt_backend_answers_with_the_stored_login() {
    let provider = ChatGptLogin::new(credentials()).provider();
    let model = std::env::var("CHATGPT_MODEL").unwrap_or_else(|_| "gpt-5.5".to_owned());
    answers(&provider, model).await;
}

#[tokio::test]
#[ignore = "usa o login do Grok guardado em ~/.trama"]
async fn the_real_grok_proxy_answers_with_the_stored_login() {
    let provider = GrokLogin::new(credentials()).provider();
    let model = std::env::var("GROK_MODEL").unwrap_or_else(|_| "grok-4".to_owned());
    answers(&provider, model).await;
}
