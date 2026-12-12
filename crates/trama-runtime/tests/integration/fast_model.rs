//! The Fast model of each provider (L195), `model_preferences.provider_roles.<id>.fast`: the
//! auxiliary requests of a thread, as its title (H19), run on the Fast model of the thread's
//! provider; with Parent Model, on the thread's model; with Global, on the default model of the
//! auxiliary requests; with Unavailable, or without the setting, as the H19 does.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use trama_runtime::{ModelSpec, Prompt};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

fn title() -> Reply {
    let fields = json!({"title": "Fast", "summary": "S.", "keywords": [], "intents": []});
    Reply::sse(
        message_start("msg_t", 40)
            + &text_block(0, &[&fields.to_string()])
            + &message_end("end_turn", 30),
    )
}

/// The model of the title request of a new thread, with these settings.
async fn title_model(env: &Env, server: &TestServer, settings: &Value) -> String {
    title_model_for(
        env,
        server,
        settings,
        ModelSpec::new("anthropic", "claude-opus-5-5"),
    )
    .await
}

async fn title_model_for(
    env: &Env,
    server: &TestServer,
    settings: &Value,
    model: ModelSpec,
) -> String {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let before = server.side_requests().len();
    server.reply(answer("Ok."));
    server.side_reply(title());
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Check the build").with_model(model);
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    finish(handle).await;
    env.runtime.wait_titles().await;
    let requests = server.side_requests();
    assert_eq!(requests.len(), before + 1, "one title request");
    requests[before].json()["model"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_uses_its_explicit_fast_model_for_the_title() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/custom/v1/models",
        listing(vec![listed("parent", 32_000), listed("fast", 32_000)]),
    );
    let settings = |fast| {
        json!({
            "providers": { "custom": { "api": "messages", "base_url": format!("{}/custom", server.base_url()) } },
            "model_preferences": { "provider_roles": { "custom": { "fast": fast } } }
        })
    };
    for (choice, expected) in [("parent_model", "parent"), ("fast", "fast")] {
        assert_eq!(
            title_model_for(
                &env,
                &server,
                &settings(choice),
                ModelSpec::new("custom", "parent")
            )
            .await,
            expected
        );
    }
}

fn fast(value: &str) -> Value {
    json!({ "model_preferences": { "provider_roles": { "anthropic": { "fast": value } } } })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_runs_on_the_fast_model_of_the_threads_provider() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
        ]),
    );

    assert_eq!(
        title_model(&env, &server, &json!({})).await,
        "claude-opus-5-5",
        "without the setting, as the H19"
    );
    assert_eq!(
        title_model(&env, &server, &fast("claude-haiku-4-5")).await,
        "claude-haiku-4-5"
    );
    assert_eq!(
        title_model(&env, &server, &fast("parent_model")).await,
        "claude-opus-5-5"
    );
    assert_eq!(
        title_model(&env, &server, &fast("unavailable")).await,
        "claude-opus-5-5"
    );
    let mut global = fast("global");
    global["model"] = json!("anthropic/claude-haiku-4-5");
    assert_eq!(
        title_model(&env, &server, &global).await,
        "claude-haiku-4-5",
        "Global is the default model of the auxiliary requests"
    );
}
