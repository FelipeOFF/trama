//! The "`ChatGPT` Subscription" and "Grok" sources in the model selector (#226), in the GPUI test
//! context: with the account's login stored, each source lists the models of its fake server,
//! and a model chosen from it runs the next turn.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{Entity, Modifiers, VisualTestContext};
use serde_json::json;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ThreadId, Timestamp};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};

use crate::common::server::TestServer;
use crate::common::{Env, Reply, answer, bounds, openai, shows, until};

/// Opens the thread from the sidebar and waits for its transcript.
fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

/// Keeps a login of the account valid for an hour, as `trama auth login` does.
fn signed_in(env: &Env, provider: &ProviderId, access: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires = Timestamp::from_millis(i64::try_from(now.as_millis()).unwrap() + 3_600_000);
    let tokens = OAuthTokens::new("rt-kept")
        .with_access(access, Some(expires))
        .with_account("account-1");
    Credentials::new(env.runtime().instance().dir(), env.keys.clone())
        .set(provider, Credential::OAuth(tokens))
        .unwrap();
}

/// The Codex backend of the subscription and the Grok proxy, each with its listing, as the
/// instance's settings point the two providers to them.
fn subscription_servers(env: &Env) -> (TestServer, TestServer) {
    let chatgpt = env.tokio.block_on(TestServer::start());
    let grok = env.tokio.block_on(TestServer::start());
    chatgpt.always(
        "GET",
        "/models",
        openai::catalog(vec![openai::catalog_model(
            "gpt-6-luna",
            &["low", "medium"],
            Some("low"),
            400_000,
        )]),
    );
    grok.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [{
                "model": "grok-4.7", "name": "Grok 4.7", "apiBackend": "responses",
                "contextWindow": 512_000,
            }] }),
        ),
    );
    let settings = json!({ "providers": {
        "chatgpt": { "base_url": chatgpt.base_url() },
        "grok": { "base_url": grok.base_url() },
    } });
    fs::write(env.settings_file(), settings.to_string()).unwrap();
    (chatgpt, grok)
}

/// A short answer of the Responses API.
fn responses_answer(text: &str) -> Reply {
    Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &[text])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", text)]),
                openai::usage_json(3, 0, 2),
            ),
    )
}

#[gpui::test]
fn the_selector_lists_both_subscriptions_and_a_grok_model_runs_the_next_turn(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    signed_in(&env, &ProviderId::Grok, "at-grok");
    let (_chatgpt, grok) = subscription_servers(&env);
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });

    cx.simulate_keystrokes("cmd-alt-/");
    until(cx, |cx| {
        shows(cx, "model-source-chatgpt".to_owned()) && shows(cx, "model-source-grok".to_owned())
    });
    // The subscriptions come before the keys (L183).
    let top = |cx: &mut VisualTestContext, source: &str| {
        bounds(cx, format!("model-source-{source}")).origin.y
    };
    assert!(top(cx, "chatgpt") < top(cx, "grok"));
    assert!(top(cx, "grok") < top(cx, "anthropic"));
    let at = bounds(cx, "model-source-chatgpt".to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| shows(cx, "model-chatgpt/gpt-6-luna".to_owned()));
    let at = bounds(cx, "model-source-grok".to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        shows(cx, "model-grok/grok-4.7".to_owned())
            && !shows(cx, "model-chatgpt/gpt-6-luna".to_owned())
    });
    cx.simulate_input("4.7");
    until(cx, |cx| !shows(cx, "model-grok/grok-4.6".to_owned()));
    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, "model-selector-grok-4.7".to_owned()));

    grok.reply(responses_answer("Grok answered."));
    cx.simulate_input("And now?");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        !view.read_with(cx, |view, cx| view.store().read(cx).is_running())
            && grok
                .requests()
                .iter()
                .any(|request| request.method == "POST" && request.path == "/responses")
    });
    let turn = grok
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/responses")
        .unwrap();
    assert_eq!(turn.header("authorization"), Some("Bearer at-grok"));
    assert_eq!(turn.json()["model"], "grok-4.7");
}
