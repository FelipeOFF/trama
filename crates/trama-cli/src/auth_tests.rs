// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::os::unix::process::ExitStatusExt;
use std::path::PathBuf;
use std::process::ExitStatus;
use std::time::Duration;

use trama_runtime::auth::{Account, AuthState, AuthStatus, DeviceCode, Found};

use super::{AuthError, agent_status, browser_note, code_note, describe, exit_reason};
use crate::output;

#[test]
fn each_source_of_a_credential_is_described_in_one_line() {
    let described: Vec<_> = [
        Ok(None),
        Ok(Some(Found::Environment("OPENAI_API_KEY"))),
        Ok(Some(Found::StoredKey)),
        Ok(Some(Found::StoredLogin {
            account: Some("acct-42".to_owned()),
        })),
        Ok(Some(Found::StoredLogin { account: None })),
        Ok(Some(Found::OpenCodeCli(PathBuf::from("/casa/auth.json")))),
        Err("o keychain recusou".to_owned()),
    ]
    .iter()
    .map(describe)
    .collect();

    assert_eq!(
        described,
        [
            "sem credencial",
            "variável de ambiente OPENAI_API_KEY",
            "chave guardada",
            "login guardado (conta acct-42)",
            "login guardado",
            "CLI do OpenCode (/casa/auth.json)",
            "erro: o keychain recusou",
        ]
    );
}

#[test]
fn each_login_state_of_the_claude_agent_has_its_line() {
    let states: Vec<_> = [
        AuthState::Authenticated,
        AuthState::Unauthenticated,
        AuthState::NotRequired,
        AuthState::Unknown,
    ]
    .into_iter()
    .map(|state| {
        agent_status(&AuthStatus {
            state,
            accounts: Vec::new(),
        })
    })
    .collect();

    assert_eq!(
        states,
        [
            "conectado\n",
            "sem login: entre com trama auth login claude-agent\n",
            "não precisa de login\n",
            "estado do login desconhecido\n",
        ]
    );
}

#[test]
fn an_account_without_email_and_not_in_use_shows_only_the_label() {
    let shown = agent_status(&AuthStatus {
        state: AuthState::Authenticated,
        accounts: vec![Account {
            label: "Equipe".to_owned(),
            description: None,
            active: Some(false),
            name: None,
            email: None,
            organization: None,
        }],
    });

    assert_eq!(shown, "conectado\n              · Equipe\n");
}

#[test]
fn the_device_code_shows_the_page_the_code_and_the_minutes_it_lasts() {
    let note = code_note(&DeviceCode {
        user_code: "WDJB-MJHT".to_owned(),
        verification_uri: "https://github.com/login/device".to_owned(),
        verification_uri_complete: "https://github.com/login/device".to_owned(),
        expires_in: Duration::from_secs(899),
    });

    assert_eq!(
        note,
        "abra https://github.com/login/device e digite o código WDJB-MJHT (vale 15 min)"
    );
    assert_eq!(
        browser_note("https://auth.openai.com/oauth/authorize?state=1"),
        "abra esta página no navegador para entrar: \
         https://auth.openai.com/oauth/authorize?state=1"
    );
}

#[test]
fn a_terminal_login_that_did_not_exit_with_zero_says_how_it_ended() {
    assert_eq!(
        exit_reason(ExitStatus::from_raw(3 << 8)),
        "saiu com o código 3"
    );
    assert_eq!(exit_reason(ExitStatus::from_raw(2)), "foi interrompido");
}

#[test]
fn an_empty_key_is_a_usage_error_and_an_interruption_is_a_cancellation() {
    assert_eq!(AuthError::EmptyKey.status(), output::USAGE);
    assert_eq!(AuthError::Interrupted.status(), output::CANCELLED);
    assert_eq!(AuthError::NotInstalled.status(), output::FAILED);
    assert_eq!(
        AuthError::NotInstalled.to_string(),
        "o Claude Agent não está instalado: entre com trama auth login claude-agent"
    );
}
