#![cfg(test)]

//! O login da conta no agente (G11), contra o agente falso: o estado, o login por terminal com o
//! reinício depois dele, o `auth/login` e o `auth/logout`.

use crate::common;

use std::ffi::OsString;

use common::{CHECKOUT, FakeAgent, Script, start, within};
use serde_json::{Value, json};
use trama_acp::{Account, AuthMethod, AuthMethodKind, AuthState, AuthStatus, Error, StartReason};
use trama_core::ThreadId;

/// O `initialize` de um agente com `auth/status` e os dois tipos de login.
fn handshake_with_login(script: Script) -> Script {
    script.expect("initialize").reply(json!({
        "protocolVersion": 2,
        "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
        "capabilities": {"session": {}, "auth": {"status": {}}},
        "authMethods": [
            {
                "type": "terminal",
                "methodId": "claude-login",
                "name": "Entrar com a conta Claude",
                "description": "Abre o login do Claude Code",
                "args": ["--cli"],
                "env": [{"name": "CLAUDE_LOGIN", "value": "1"}],
            },
            {"type": "agent", "methodId": "gateway", "name": "Gateway"},
            {"type": "_vendor", "methodId": "vendor", "name": "Outro"},
        ],
    }))
}

/// Responde o próximo `auth/status` com este resultado.
fn status(script: Script, result: Value) -> Script {
    script.expect("auth/status").reply(result)
}

const fn unauthenticated() -> AuthStatus {
    AuthStatus {
        state: AuthState::Unauthenticated,
        accounts: Vec::new(),
    }
}

fn methods(fake: &FakeAgent) -> Vec<String> {
    fake.received()
        .into_iter()
        .map(|message| message["method"].as_str().unwrap_or_default().to_owned())
        .collect()
}

#[tokio::test]
async fn the_auth_status_comes_from_the_agent_with_the_state_and_the_accounts() {
    let fake = FakeAgent::new(status(
        handshake_with_login(Script::new()),
        json!({
            "state": "authenticated",
            "accounts": [
                {
                    "label": "Claude Max",
                    "description": "Assinatura",
                    "active": true,
                    "name": "Pessoa",
                    "email": "pessoa@example.com",
                    "organization": "Org",
                },
                {"label": "Chave de API"},
            ],
        }),
    ));
    let agent = start(&fake).await;

    let status = within(agent.auth_status()).await.unwrap();

    assert_eq!(
        status,
        AuthStatus {
            state: AuthState::Authenticated,
            accounts: vec![
                Account {
                    label: "Claude Max".to_owned(),
                    description: Some("Assinatura".to_owned()),
                    active: Some(true),
                    name: Some("Pessoa".to_owned()),
                    email: Some("pessoa@example.com".to_owned()),
                    organization: Some("Org".to_owned()),
                },
                Account {
                    label: "Chave de API".to_owned(),
                    description: None,
                    active: None,
                    name: None,
                    email: None,
                    organization: None,
                },
            ],
        }
    );
    assert_eq!(fake.params("auth/status"), [json!({})]);
    assert_eq!(*agent.auth_updates().borrow(), status);
}

#[tokio::test]
async fn each_known_state_passes_through_and_an_unknown_one_is_unknown() {
    let fake = FakeAgent::new(
        [
            "unauthenticated",
            "not_required",
            "unknown",
            "_vendor_state",
        ]
        .into_iter()
        .fold(handshake_with_login(Script::new()), |script, state| {
            status(script, json!({"state": state}))
        }),
    );
    let agent = start(&fake).await;

    let mut states = Vec::new();
    for _ in 0..4 {
        states.push(within(agent.auth_status()).await.unwrap().state);
    }

    assert_eq!(
        states,
        [
            AuthState::Unauthenticated,
            AuthState::NotRequired,
            AuthState::Unknown,
            AuthState::Unknown,
        ]
    );
}

#[tokio::test]
async fn an_agent_without_auth_status_is_not_asked_and_reports_unknown() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;

    let status = within(agent.auth_status()).await.unwrap();
    within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(status, AuthStatus::UNKNOWN);
    assert_eq!(methods(&fake), ["initialize", "session/new"]);
}

#[tokio::test]
async fn a_status_update_from_the_agent_changes_the_auth_state() {
    let fake = FakeAgent::new(
        handshake_with_login(Script::new())
            .notify("auth/status_update", json!({"state": "authenticated"}))
            .notify("auth/status_update", json!({"state": 7}))
            .notify(
                "auth/status_update",
                json!({"state": "unauthenticated", "accounts": [{"label": "Claude Pro"}]}),
            ),
    );
    let agent = start(&fake).await;
    let mut updates = agent.auth_updates();

    let status = within(updates.wait_for(|status| status.state == AuthState::Unauthenticated))
        .await
        .unwrap()
        .clone();

    assert_eq!(status.accounts.len(), 1);
    assert_eq!(status.accounts[0].label, "Claude Pro");
}

#[tokio::test]
async fn the_agent_lists_the_login_methods_it_announced() {
    let fake = FakeAgent::new(handshake_with_login(Script::new()));
    let agent = start(&fake).await;

    assert_eq!(
        agent.auth_methods(),
        [
            AuthMethod {
                id: "claude-login".to_owned(),
                name: "Entrar com a conta Claude".to_owned(),
                description: Some("Abre o login do Claude Code".to_owned()),
                kind: AuthMethodKind::Terminal,
            },
            AuthMethod {
                id: "gateway".to_owned(),
                name: "Gateway".to_owned(),
                description: None,
                kind: AuthMethodKind::Agent,
            },
        ]
    );
}

#[tokio::test]
async fn the_terminal_login_is_the_agent_command_with_the_method_args_and_env() {
    let fake = FakeAgent::new(handshake_with_login(Script::new()));
    let agent = start(&fake).await;

    let login = agent.terminal_login("claude-login").unwrap();
    let by_agent = agent.terminal_login("gateway").unwrap_err();
    let unknown = agent.terminal_login("nope").unwrap_err();

    let command = fake.command();
    let mut args = command.args.clone();
    args.push(OsString::from("--cli"));
    let mut expected = command.env("CLAUDE_LOGIN", "1");
    expected.args = args;
    assert_eq!(login, expected);
    assert_eq!(
        by_agent.to_string(),
        "o login `gateway` é conduzido pelo agente, sem terminal"
    );
    assert_eq!(
        unknown.to_string(),
        "o agente não oferece o método de login `nope`"
    );
}

#[tokio::test]
async fn after_the_terminal_login_the_agent_restarts_and_the_status_is_asked_again() {
    let fake = FakeAgent::relaunching([
        status(
            handshake_with_login(Script::new()),
            json!({"state": "unauthenticated"}),
        ),
        status(
            handshake_with_login(Script::new()),
            json!({"state": "authenticated", "accounts": [{"label": "Claude Max", "active": true}]}),
        ),
    ]);
    let agent = start(&fake).await;
    let before = within(agent.auth_status()).await.unwrap();

    let after = within(agent.restart_after_login()).await.unwrap();

    assert_eq!(before, unauthenticated());
    assert_eq!(after.state, AuthState::Authenticated);
    assert_eq!(after.accounts[0].label, "Claude Max");
    assert_eq!(*agent.auth_updates().borrow(), after);
    assert_eq!(agent.start_reason(), StartReason::SignIn);
    assert_eq!(
        methods(&fake),
        ["initialize", "auth/status", "initialize", "auth/status"]
    );
}

#[tokio::test]
async fn auth_login_runs_the_agent_method_and_asks_the_status_again() {
    let fake = FakeAgent::new(status(
        handshake_with_login(Script::new())
            .expect("auth/login")
            .reply(json!({})),
        json!({"state": "authenticated"}),
    ));
    let agent = start(&fake).await;

    let terminal = within(agent.login("claude-login")).await.unwrap_err();
    let status = within(agent.login("gateway")).await.unwrap();

    assert!(
        matches!(terminal, Error::TerminalLogin { .. }),
        "{terminal:?}"
    );
    assert_eq!(
        terminal.to_string(),
        "o login `claude-login` roda num terminal, com o comando que o Trama entrega"
    );
    assert_eq!(status.state, AuthState::Authenticated);
    assert_eq!(fake.params("auth/login"), [json!({"methodId": "gateway"})]);
    assert_eq!(methods(&fake), ["initialize", "auth/login", "auth/status"]);
}

#[tokio::test]
async fn logout_runs_only_when_the_agent_allows_it() {
    let allows = FakeAgent::new(status(
        handshake_with_login(Script::new())
            .expect("auth/logout")
            .reply(json!({})),
        json!({"state": "unauthenticated"}),
    ));
    let refuses = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let with_login = start(&allows).await;
    let without_login = start(&refuses).await;

    let signed_out = within(with_login.logout()).await.unwrap();
    let refused = within(without_login.logout()).await.unwrap_err();
    within(without_login.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert!(with_login.can_sign_out());
    assert_eq!(signed_out, unauthenticated());
    assert_eq!(allows.params("auth/logout"), [json!({})]);
    assert!(!without_login.can_sign_out());
    assert_eq!(refused.to_string(), "o agente não permite sair da conta");
    assert_eq!(methods(&refuses), ["initialize", "session/new"]);
}

#[tokio::test]
async fn login_recebe_o_ambiente_inteiro_do_agente_sem_chave_de_api() {
    use trama_acp::{API_KEY_ENV, Agent};
    let fake = FakeAgent::relaunching([
        handshake_with_login(Script::new()),
        Script::new().handshake(),
    ]);
    let agent = within(Agent::start(
        fake.command()
            .env("HOME", "/home/pessoa")
            .env("PATH", "/usr/bin:/bin")
            .env("TRAMA_TEST_EXTRA", "preservado")
            .env(API_KEY_ENV, "chave-falsa"),
    ))
    .await
    .unwrap();
    let login = agent.terminal_login("claude-login").unwrap();
    let env: std::collections::BTreeMap<_, _> = login
        .env
        .iter()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect();
    assert_eq!(env.get("HOME").map(String::as_str), Some("/home/pessoa"));
    assert_eq!(
        env.get("TRAMA_TEST_EXTRA").map(String::as_str),
        Some("preservado")
    );
    assert_eq!(env.get("CLAUDE_LOGIN").map(String::as_str), Some("1"));
    assert!(!env.contains_key(API_KEY_ENV));
    let login_agent = within(Agent::start(login)).await.unwrap();
    assert_eq!(
        fake.launched()[1].env.get("HOME"),
        Some(&"/home/pessoa".to_owned())
    );
    drop(login_agent);
}

#[tokio::test]
async fn resposta_de_status_nao_sobrescreve_notificacao_mais_nova() {
    let fake = FakeAgent::new(
        handshake_with_login(Script::new())
            .expect("auth/status")
            .notify(
                "auth/status_update",
                json!({"state": "authenticated", "accounts": [{"label": "Conta nova"}]}),
            )
            .reply(json!({"state": "unauthenticated"})),
    );
    let agent = start(&fake).await;
    let status = within(agent.auth_status()).await.unwrap();
    assert_eq!(status.state, AuthState::Authenticated);
    assert_eq!(status.accounts[0].label, "Conta nova");
    assert_eq!(*agent.auth_updates().borrow(), status);
}

#[tokio::test]
async fn login_valida_o_metodo_no_mesmo_processo_que_receberia_o_pedido() {
    let fake = FakeAgent::relaunching([
        handshake_with_login(Script::new()).new_session("sess-1").accept_prompt("user-1").exit(3),
        Script::new().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "agente-falso", "version": "0.107.0"},
            "capabilities": {"session": {}},
            "authMethods": [{"type": "terminal", "methodId": "gateway", "name": "Login", "args": []}],
        })).expect("auth/login").reply(json!({})),
    ]);
    let (agent, session) = common::session(&fake).await;
    common::collect(
        session
            .prompt("Oi", trama_acp::CancellationToken::new())
            .unwrap(),
    )
    .await;
    let result = within(agent.login("gateway")).await;
    assert!(
        matches!(result, Err(Error::TerminalLogin { .. })),
        "{result:?}"
    );
    assert!(fake.params("auth/login").is_empty());
}

#[tokio::test]
async fn the_newest_auth_query_wins_in_both_response_orders() {
    for newest_first in [false, true] {
        let script = handshake_with_login(Script::new())
            .expect("auth/status")
            .save_request("old")
            .expect("auth/status");
        let old = json!({"state":"unauthenticated"});
        let new = json!({"state":"authenticated"});
        let script = if newest_first {
            script.reply(new).reply_saved("old", old)
        } else {
            script.reply_saved("old", old).reply(new)
        };
        let fake = FakeAgent::new(script);
        let agent = start(&fake).await;
        let (_, newest) =
            within(async { tokio::join!(biased; agent.auth_status(), agent.auth_status()) }).await;
        assert_eq!(
            newest.unwrap().state,
            AuthState::Authenticated,
            "newest_first={newest_first}"
        );
        assert_eq!(
            agent.auth_updates().borrow().state,
            AuthState::Authenticated
        );
        assert_eq!(fake.params("auth/status"), [json!({}), json!({})]);
    }
}
