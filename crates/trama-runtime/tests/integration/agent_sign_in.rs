//! The "Sign In" of an agent (L194): its terminal login runs in a terminal of the app, and its
//! login is asked again once the terminal ends. The agent and its login command are the fake
//! agent of the tests; no real agent signs in.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::agent::{FakeAgent, Script};
use common::{Env, TestServer, wait_until};
use serde_json::json;
use trama_runtime::{LoginState, RuntimeError, TerminalSize};

const SIZE: TerminalSize = TerminalSize {
    columns: 80,
    rows: 12,
};

/// The agent's process that offers a terminal login and answers it is signed out.
fn offers_terminal_login() -> Script {
    Script::default().expect("initialize").reply(json!({
        "protocolVersion": 2,
        "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
        "capabilities": {"session": {}, "auth": {"status": {}}},
        "authMethods": [{
            "type": "terminal", "methodId": "claude-login", "name": "Log in",
            "args": ["--login"], "env": [{"name": "TRAMA_FAKE_LOGIN", "value": "1"}],
        }],
    }))
}

fn signed_in() -> Script {
    Script::handshake_with(json!({"session": {}, "auth": {"status": {}}}))
        .expect("auth/status")
        .reply(json!({"state": "authenticated"}))
}

fn turn_on(env: &Env) {
    fs::write(
        env.runtime.instance().settings(),
        json!({"agents": {"claude-agent": {"enabled": true}}}).to_string(),
    )
    .unwrap();
}

fn login(env: &Env) -> LoginState {
    env.runtime
        .agent_states()
        .unwrap()
        .into_iter()
        .find(|state| state.id == "claude-agent")
        .unwrap()
        .login
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sign_in_runs_the_terminal_login_and_asks_the_login_again_when_it_ends() {
    let server = TestServer::start().await;
    // The probe that finds the login, the login in the terminal, then the new check.
    let fake = FakeAgent::new([
        offers_terminal_login(),
        Script::default().exit(0),
        signed_in(),
    ]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;
    turn_on(&env);

    let sign_in = env
        .runtime
        .start_agent_sign_in("claude-agent", SIZE)
        .await
        .unwrap();
    assert_eq!(sign_in.method, "Log in");
    let terminal = &sign_in.terminal;

    wait_until("the agent is asked its login again", async || {
        (login(&env) == LoginState::SignedIn).then_some(())
    })
    .await;
    let launch = fake.launch(1);
    let args: Vec<String> = serde_json::from_value(launch["args"].clone()).unwrap();
    assert!(args.contains(&"--login".to_owned()), "{launch}");
    assert_eq!(launch["env"]["TRAMA_FAKE_LOGIN"], json!("1"));
    let ended = env
        .runtime
        .terminals(terminal.thread)
        .into_iter()
        .find(|info| info.id == terminal.id)
        .unwrap();
    assert!(!ended.running);
    assert_eq!(ended.exit_code, Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_is_off_or_without_a_terminal_login_does_not_sign_in() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([signed_in()]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;

    let off = env.runtime.start_agent_sign_in("claude-agent", SIZE).await;
    assert!(matches!(off, Err(RuntimeError::AgentOff { .. })), "{off:?}");
    assert_eq!(fake.launched(), 0, "an agent that is off does not start");

    turn_on(&env);
    let without = env.runtime.start_agent_sign_in("claude-agent", SIZE).await;
    assert!(
        matches!(without, Err(RuntimeError::NoTerminalSignIn { .. })),
        "{without:?}"
    );
    assert_ne!(login(&env), LoginState::Checking);
    assert!(
        env.runtime
            .start_agent_sign_in("not-an-agent", SIZE)
            .await
            .is_err()
    );
}

/// The answer of `kimi acp` 2.9.1 to either `initialize` (#237): it speaks the ACP v1, announces
/// one terminal login with `args` and the older `_meta.terminal-auth`, and has no `auth/status`.
fn kimi_handshake() -> Script {
    Script::default().expect("initialize").reply(json!({
        "protocolVersion": 1,
        "agentInfo": {"name": "Kimi Code", "version": "2.9.1"},
        "agentCapabilities": {"auth": {"logout": {}}},
        "authMethods": [{
            "id": "login",
            "type": "terminal",
            "name": "Login with Kimi account",
            "args": ["--login"],
            "_meta": {"terminal-auth": {"command": "kimi", "args": ["login"]}},
        }],
    }))
}

#[tokio::test(flavor = "multi_thread")]
async fn the_sign_in_runs_the_terminal_login_a_v1_agent_announces() {
    let server = TestServer::start().await;
    // The probe offered the v2 and restarted in the v1, the login in the terminal, then the
    // check after it.
    let fake = FakeAgent::new([
        kimi_handshake(),
        kimi_handshake(),
        Script::default().exit(0),
        kimi_handshake(),
        kimi_handshake(),
        kimi_handshake(),
    ]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;
    turn_on(&env);

    let sign_in = env
        .runtime
        .start_agent_sign_in("claude-agent", SIZE)
        .await
        .unwrap();

    assert_eq!(sign_in.method, "Login with Kimi account");
    wait_until("the terminal login ends", async || {
        env.runtime
            .terminals(sign_in.terminal.thread)
            .into_iter()
            .find(|info| info.id == sign_in.terminal.id)
            .filter(|info| !info.running)
            .map(|info| info.exit_code)
    })
    .await;
    let launch = fake.launch(2);
    let args: Vec<String> = serde_json::from_value(launch["args"].clone()).unwrap();
    assert_eq!(args.last().map(String::as_str), Some("--login"), "{launch}");
}
