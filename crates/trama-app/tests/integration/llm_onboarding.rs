//! The onboarding "Choose your LLM provider" of the first opening (#214, L146), in the GPUI test
//! context: "Set Up Later" closes it for good, and the provider signed in there becomes the model
//! of the first thread.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use trama_app::{LocalAccount, TramaWindow};

use crate::common::agent::FakeAgent;
use crate::common::server::TestServer;
use crate::common::{Env, PERSON, Reply, openai, shows, until};

fn click(cx: &mut VisualTestContext, selector: &str) {
    let selector = Box::leak(selector.to_owned().into_boxed_str());
    let mut target = None;
    until(cx, |cx| {
        target = cx.debug_bounds(selector);
        target.is_some()
    });
    cx.simulate_click(target.unwrap().center(), Modifiers::none());
}

fn settings(env: &Env) -> Value {
    serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap_or_default())
        .unwrap_or_default()
}

/// The main window, with the onboarding the first opening shows.
fn opened<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (Entity<TramaWindow>, &'a mut VisualTestContext) {
    let (window, cx) = env.open(cx);
    window.update_in(cx, |window, w, cx| {
        window.show_onboarding_on_first_open(w, cx);
    });
    (window, cx)
}

fn onboarding_open(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, _| window.onboarding_open())
}

#[gpui::test]
fn the_app_opens_on_the_onboarding_the_first_time(cx: &TestAppContext) {
    let env = Env::new();
    cx.executor().allow_parking();
    cx.update(|cx| trama_app::init(cx).unwrap());

    let window = cx
        .update(|cx| {
            trama_app::open_window(
                Arc::clone(&env.host),
                Arc::new(LocalAccount::named(PERSON)),
                cx,
            )
        })
        .unwrap();
    cx.run_until_parked();

    assert!(
        window
            .read_with(cx, |window, _| window.onboarding_open())
            .unwrap()
    );
}

#[gpui::test]
fn only_one_window_of_the_instance_shows_the_onboarding(cx: &TestAppContext) {
    let env = Env::new();
    cx.executor().allow_parking();
    let (first, second) = cx.update(|cx| {
        trama_app::init(cx).unwrap();
        let account = Arc::new(LocalAccount::named(PERSON));
        let first = trama_app::open_window(Arc::clone(&env.host), account.clone(), cx).unwrap();
        let second = trama_app::open_window(Arc::clone(&env.host), account, cx).unwrap();
        (first, second)
    });

    assert!(
        first
            .read_with(cx, |window, _| window.onboarding_open())
            .unwrap()
    );
    assert!(
        !second
            .read_with(cx, |window, _| window.onboarding_open())
            .unwrap()
    );
}

#[gpui::test]
fn set_up_later_closes_the_onboarding_for_good_without_a_model(cx: &mut TestAppContext) {
    let env = Env::new();
    fs::write(
        env.settings_file(),
        r#"{"model":"anthropic/claude-opus-5-5"}"#,
    )
    .unwrap();
    let (window, cx) = opened(&env, cx);

    until(cx, |cx| shows(cx, "llm-onboarding".to_owned()));
    for choice in ["chatgpt", "claude-code", "later"] {
        assert!(
            shows(cx, format!("llm-onboarding-choice-{choice}")),
            "{choice}"
        );
    }
    click(cx, "llm-onboarding-choice-later");

    until(cx, |cx| !onboarding_open(&window, cx));
    assert!(!shows(cx, "llm-onboarding".to_owned()));
    // It only closes the card and keeps the end (L193): the settings stay closed.
    assert!(
        cx.update(|_, cx| trama_app::settings_window::current(cx))
            .is_none()
    );
    let kept = settings(&env);
    assert_eq!(kept["onboarding"]["llm_provider_completed"], json!(true));
    assert_eq!(kept["model"], json!("anthropic/claude-opus-5-5"));
    window.update_in(cx, |window, w, cx| {
        window.show_onboarding_on_first_open(w, cx);
    });
    cx.run_until_parked();
    assert!(
        !onboarding_open(&window, cx),
        "it does not come back by itself"
    );
}

#[gpui::test]
fn the_onboarding_can_retry_when_saving_settings_fails(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = opened(&env, cx);
    fs::write(env.settings_file(), "{").unwrap();

    click(cx, "llm-onboarding-choice-later");
    assert!(onboarding_open(&window, cx));

    fs::write(
        env.settings_file(),
        r#"{"model":"anthropic/claude-opus-5-5"}"#,
    )
    .unwrap();
    click(cx, "llm-onboarding-finish");
    until(cx, |cx| !onboarding_open(&window, cx));
    let kept = settings(&env);
    assert_eq!(kept["model"], json!("anthropic/claude-opus-5-5"));
    assert_eq!(kept["onboarding"]["llm_provider_completed"], json!(true));
}

#[gpui::test]
fn window_shortcuts_do_not_take_focus_from_the_onboarding(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = opened(&env, cx);
    until(cx, |cx| shows(cx, "llm-onboarding".to_owned()));

    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    cx.simulate_keystrokes(&format!("{modifier}-k tab tab enter"));
    cx.run_until_parked();

    assert!(!onboarding_open(&window, cx));
    assert!(window.read_with(cx, |window, _| window.command_palette().is_none()));
}

/// A JWT whose claims the login reads, without a real signature.
fn chatgpt_access(account: &str) -> String {
    let header = URL_SAFE_NO_PAD.encode(br#"{"alg":"RS256","typ":"JWT"}"#);
    let claims = json!({
        "https://api.openai.com/auth": { "chatgpt_account_id": account, "chatgpt_plan_type": "plus" },
        "sub": "user-1"
    });
    let payload = URL_SAFE_NO_PAD.encode(claims.to_string());
    format!("{header}.{payload}.signature")
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

/// The browser coming back from the issuer to the login's local callback.
async fn redirect(authorize: &str, code: &str) -> String {
    let authorize = url::Url::parse(authorize).unwrap();
    let params: std::collections::HashMap<_, _> = authorize.query_pairs().into_owned().collect();
    let mut back = url::Url::parse(&params["redirect_uri"]).unwrap();
    back.query_pairs_mut()
        .append_pair("code", code)
        .append_pair("state", &params["state"]);
    let port = back.port().unwrap();
    let path = format!("{}?{}", back.path(), back.query().unwrap());
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .unwrap();
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .as_bytes(),
        )
        .await
        .unwrap();
    let mut page = String::new();
    stream.read_to_string(&mut page).await.unwrap();
    page
}

#[gpui::test]
fn the_chatgpt_signed_in_from_the_onboarding_is_the_model_of_the_first_thread(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let issuer = env.tokio.block_on(TestServer::start());
    let backend = env.tokio.block_on(TestServer::start());
    backend.always(
        "GET",
        "/models",
        openai::catalog(vec![openai::catalog_model(
            "gpt-6-luna",
            &["low", "medium"],
            Some("low"),
            400_000,
        )]),
    );
    issuer.reply(Reply::json(
        200,
        json!({
            "access_token": chatgpt_access("account-1"),
            "token_type": "Bearer",
            "refresh_token": "rt-1",
            "expires_in": 3600,
        }),
    ));
    fs::write(
        env.settings_file(),
        json!({ "providers": { "chatgpt": {
            "issuer": issuer.base_url(),
            "callback_port": free_port(),
            "base_url": backend.base_url(),
        } } })
        .to_string(),
    )
    .unwrap();
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-chatgpt");
    let mut authorize = None;
    until(cx, |cx| {
        authorize = cx.opened_url();
        authorize.is_some()
    });
    until(cx, |cx| {
        shows(cx, "llm-onboarding-cancel-chatgpt".to_owned())
    });
    trama_runtime::edit_settings_file(&env.settings_file(), |values| {
        values.insert(
            "composer".to_owned(),
            json!({"paste_attachment_chars": 123}),
        );
    })
    .unwrap();
    let page = env.tokio.block_on(redirect(&authorize.unwrap(), "code-1"));
    assert!(page.starts_with("HTTP/1.1 200"), "{page}");

    until(cx, |cx| !onboarding_open(&window, cx));
    let kept = settings(&env);
    assert_eq!(kept["model"], json!("chatgpt/gpt-6-luna"));
    assert_eq!(kept["onboarding"]["llm_provider_completed"], json!(true));
    assert_eq!(kept["composer"]["paste_attachment_chars"], json!(123));
    assert_eq!(kept["providers"]["chatgpt"]["issuer"], issuer.base_url());
    window.update(cx, |window, cx| {
        window
            .sidebar()
            .update(cx, trama_app::Sidebar::new_thread_without_project);
    });
    until(cx, |cx| {
        window.read_with(cx, |window, _| window.thread_view().is_some())
    });
    let thread = window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .unwrap()
            .read(cx)
            .store()
            .read(cx)
            .thread()
    });
    let default = env
        .tokio
        .block_on(env.runtime().thread_default_model(thread))
        .unwrap();
    assert!(default.follows());
    assert_eq!(default.model.unwrap().to_string(), "chatgpt/gpt-6-luna");
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.uses_default_model()
                    && store
                        .next_model()
                        .is_some_and(|model| model.to_string() == "chatgpt/gpt-6-luna")
            })
        })
    });
}

/// The fake Claude Agent's process that only answers its login, in `state`.
fn login(state: &str) -> Vec<Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}, "auth": {"status": {}}},
        }}),
        json!({"expect": "auth/status"}),
        json!({"reply": {"state": state}}),
    ]
}

#[gpui::test]
fn the_claude_agent_connected_from_the_onboarding_waits_for_the_sign_in_and_becomes_the_default(
    cx: &mut TestAppContext,
) {
    let agent = FakeAgent::launches(vec![login("unauthenticated"), login("authenticated")]);
    let env = Env::with_agent_off(&agent);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-claude-code");
    click(cx, "claude-code-onboarding-continue");

    click(cx, "claude-code-onboarding-check-sign-in");
    until(cx, |cx| !onboarding_open(&window, cx));
    let kept = settings(&env);
    assert_eq!(kept["agents"]["claude-agent"]["enabled"], json!(true));
    assert_eq!(kept["model"], json!("claude-agent/default"));
    assert_eq!(kept["onboarding"]["llm_provider_completed"], json!(true));
    assert!(
        cx.update(|_, cx| trama_app::settings_window::current(cx))
            .is_none(),
        "choosing a provider does not open the settings"
    );
}

#[gpui::test]
fn a_claude_agent_that_does_not_start_shows_the_failure_and_back_returns_to_the_choices(
    cx: &mut TestAppContext,
) {
    let agent = FakeAgent::launches(vec![vec![json!({"exit": 3})]]);
    let env = Env::with_agent_off(&agent);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-claude-code");
    click(cx, "claude-code-onboarding-continue");

    until(cx, |cx| {
        shows(cx, "claude-code-onboarding-retry".to_owned())
    });
    click(cx, "llm-onboarding-claude-code-back");
    until(cx, |cx| shows(cx, "llm-onboarding-choice-later".to_owned()));
    assert!(onboarding_open(&window, cx));
    assert_eq!(settings(&env).get("model"), None);
}

#[gpui::test]
fn back_discards_the_claude_agent_result_while_the_login_is_checked(cx: &mut TestAppContext) {
    let dir = tempfile::tempdir().unwrap();
    let finish = dir.path().join("allow-login");
    let mut steps = login("authenticated");
    steps.insert(3, json!({"wait_for_file": finish}));
    let agent = FakeAgent::launches(vec![steps]);
    let env = Env::with_agent_off(&agent);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-claude-code");
    click(cx, "claude-code-onboarding-continue");
    until(cx, |cx| {
        shows(cx, "claude-code-onboarding-checking".to_owned())
    });
    click(cx, "llm-onboarding-claude-code-back");
    fs::write(&finish, b"ready").unwrap();
    until(cx, |_| {
        env.runtime().agent_states().unwrap().iter().any(|agent| {
            agent.id == "claude-agent" && agent.login == trama_runtime::LoginState::SignedIn
        })
    });
    assert!(onboarding_open(&window, cx));
    assert!(shows(cx, "llm-onboarding-choice-later".to_owned()));
    assert_eq!(settings(&env).get("model"), None);
}

#[gpui::test]
fn tab_and_shift_tab_move_between_the_choices_and_enter_goes_on(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = opened(&env, cx);
    until(cx, |cx| shows(cx, "llm-onboarding".to_owned()));

    // ChatGPT, Claude Agent, Set Up Later, Claude Agent, Set Up Later.
    cx.simulate_keystrokes("tab tab shift-tab tab enter");

    until(cx, |cx| !onboarding_open(&window, cx));
    assert_eq!(
        settings(&env)["onboarding"]["llm_provider_completed"],
        json!(true)
    );
}

#[gpui::test]
fn the_claude_agent_setup_can_be_completed_with_the_keyboard(cx: &mut TestAppContext) {
    let agent = FakeAgent::launches(vec![login("unauthenticated"), login("authenticated")]);
    let env = Env::with_agent_off(&agent);
    let (window, cx) = opened(&env, cx);
    until(cx, |cx| shows(cx, "llm-onboarding".to_owned()));

    cx.simulate_keystrokes("tab enter");
    until(cx, |cx| {
        shows(cx, "claude-code-onboarding-continue".to_owned())
    });
    cx.simulate_keystrokes("enter");
    assert!(!shows(cx, "claude-code-onboarding-continue".to_owned()));
    until(cx, |cx| {
        shows(cx, "claude-code-onboarding-check-sign-in".to_owned())
    });
    // Sign In, Check Sign-in, Back, Check Sign-in.
    cx.simulate_keystrokes("tab tab shift-tab enter");
    until(cx, |cx| !onboarding_open(&window, cx));
    assert_eq!(settings(&env)["model"], json!("claude-agent/default"));
}

/// The `ChatGPT` login on the fake issuer, at a free port of its own.
fn chatgpt_login(env: &Env, issuer: &TestServer) {
    fs::write(
        env.settings_file(),
        json!({ "providers": { "chatgpt": {
            "issuer": issuer.base_url(),
            "callback_port": free_port(),
        } } })
        .to_string(),
    )
    .unwrap();
}

#[gpui::test]
fn a_chatgpt_sign_in_that_fails_comes_back_to_the_choices_saying_so(cx: &mut TestAppContext) {
    let env = Env::new();
    let issuer = env.tokio.block_on(TestServer::start());
    issuer.reply(Reply::json(
        400,
        json!({"error": "invalid_grant", "error_description": "The code expired."}),
    ));
    chatgpt_login(&env, &issuer);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-chatgpt");
    let mut authorize = None;
    until(cx, |cx| {
        authorize = cx.opened_url();
        authorize.is_some()
    });
    until(cx, |cx| shows(cx, "llm-onboarding-open-browser".to_owned()));
    env.tokio.block_on(redirect(&authorize.unwrap(), "code-1"));

    until(cx, |cx| shows(cx, "llm-onboarding-error".to_owned()));
    assert!(shows(cx, "llm-onboarding-choice-chatgpt".to_owned()));
    assert!(onboarding_open(&window, cx));
    assert_eq!(settings(&env).get("onboarding"), None);
}

#[gpui::test]
fn cancel_stops_the_chatgpt_sign_in_and_returns_to_the_choices(cx: &mut TestAppContext) {
    let env = Env::new();
    let issuer = env.tokio.block_on(TestServer::start());
    chatgpt_login(&env, &issuer);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-chatgpt");
    until(cx, |cx| cx.opened_url().is_some());
    let first = cx.opened_url().unwrap();
    click(cx, "llm-onboarding-cancel-chatgpt");

    until(cx, |cx| shows(cx, "llm-onboarding-choice-later".to_owned()));
    assert!(!shows(cx, "llm-onboarding-error".to_owned()));
    assert!(onboarding_open(&window, cx));
    assert!(issuer.requests().is_empty(), "nothing went to the issuer");

    click(cx, "llm-onboarding-choice-chatgpt");
    until(cx, |cx| {
        cx.opened_url().as_ref().is_some_and(|page| page != &first)
    });
    click(cx, "llm-onboarding-cancel-chatgpt");
}

#[gpui::test]
fn closing_the_window_releases_the_chatgpt_callback(cx: &mut TestAppContext) {
    let env = Env::new();
    let issuer = env.tokio.block_on(TestServer::start());
    chatgpt_login(&env, &issuer);
    let (window, cx) = opened(&env, cx);
    click(cx, "llm-onboarding-choice-chatgpt");
    until(cx, |cx| cx.opened_url().is_some());
    let port = settings(&env)["providers"]["chatgpt"]["callback_port"]
        .as_u64()
        .unwrap();
    let port = u16::try_from(port).unwrap();

    drop(window);
    cx.update(|window, _| window.remove_window());
    until(cx, |_| {
        std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
    });
    assert_eq!(settings(&env).get("onboarding"), None);
    assert!(issuer.requests().is_empty());
}

/// The fake Claude Agent's process that answers its login, in `state`, and offers its login in a
/// terminal.
fn login_with_terminal(state: &str) -> Vec<Value> {
    vec![
        json!({"expect": "initialize"}),
        json!({"reply": {
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": "0.107.0"},
            "capabilities": {"session": {}, "auth": {"status": {}}},
            "authMethods": [{
                "type": "terminal", "methodId": "claude-login", "name": "Log in",
                "args": ["--login"],
            }],
        }}),
        json!({"expect": "auth/status"}),
        json!({"reply": {"state": state}}),
    ]
}

#[gpui::test]
fn the_claude_agent_signs_in_in_a_terminal_of_the_card_and_becomes_the_default(
    cx: &mut TestAppContext,
) {
    let done = tempfile::tempdir().unwrap();
    let signed = done.path().join("signed-in");
    let agent = FakeAgent::launches(vec![
        login_with_terminal("unauthenticated"),
        // The probe of the sign-in, then the login in the terminal, which ends when the test
        // lets it, then the new check.
        login_with_terminal("unauthenticated"),
        vec![json!({"wait_for_file": signed}), json!({"exit": 0})],
        login("authenticated"),
    ]);
    let env = Env::with_agent_off(&agent);
    let (window, cx) = opened(&env, cx);

    click(cx, "llm-onboarding-choice-claude-code");
    click(cx, "claude-code-onboarding-continue");
    click(cx, "claude-code-onboarding-sign-in");

    until(cx, |cx| {
        shows(cx, "claude-code-onboarding-terminal".to_owned())
    });
    fs::write(&signed, "").unwrap();
    until(cx, |cx| !onboarding_open(&window, cx));
    let kept = settings(&env);
    assert_eq!(kept["model"], json!("claude-agent/default"));
}
