//! The "`ChatGPT` Subscription" and "Grok" sources of the native agent (#226): with the account's
//! login stored, each one is a source of the model selector, named as the reference names it,
//! with the models its fake server lists, and a model chosen from it runs the next turn.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{Env, Reply, TestServer, finish, openai, streamed_text};
use serde_json::json;
use trama_core::{StopReason, ThreadId, Timestamp, TurnState};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::{CatalogSource, ModelCatalog, Prompt};

/// The fake servers: Anthropic, for the thread's first turn, the Codex backend of the `ChatGPT`
/// subscription and the Grok proxy.
struct Servers {
    anthropic: TestServer,
    chatgpt: TestServer,
    grok: TestServer,
}

impl Servers {
    async fn start() -> Self {
        Self {
            anthropic: TestServer::start().await,
            chatgpt: TestServer::start().await,
            grok: TestServer::start().await,
        }
    }
}

/// A runtime whose `chatgpt` and `grok` providers talk to the fake servers, over SSE.
async fn env(servers: &Servers) -> Env {
    let anthropic = servers.anthropic.base_url();
    let env = Env::with(&servers.anthropic, |options| {
        options.with_env(common::without_agent(move |name| match name {
            "ANTHROPIC_API_KEY" => Some("sk-ant-test".to_owned()),
            "ANTHROPIC_BASE_URL" => Some(anthropic.clone()),
            "TRAMA_DISABLE_OPENAI_WEBSOCKET" => Some("1".to_owned()),
            _ => None,
        }))
    })
    .await;
    let settings = json!({ "providers": {
        "chatgpt": { "base_url": servers.chatgpt.base_url() },
        "grok": { "base_url": servers.grok.base_url() },
    } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    env
}

/// Keeps a login of the account valid for an hour, as `trama auth login` does.
fn signed_in(env: &Env, provider: &ProviderId, access: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires = Timestamp::from_millis(i64::try_from(now.as_millis()).unwrap() + 3_600_000);
    let tokens = OAuthTokens::new("rt-kept")
        .with_access(access, Some(expires))
        .with_account("account-1");
    Credentials::new(env.runtime.instance().dir(), env.keys.clone())
        .set(provider, Credential::OAuth(tokens))
        .unwrap();
}

/// A model of the Codex backend's catalog with the name it shows, as the reference reads it
/// (`CatalogModel::display_name`).
fn named(mut model: serde_json::Value, name: &str) -> serde_json::Value {
    model["display_name"] = json!(name);
    model
}

fn unnamed(mut model: serde_json::Value) -> serde_json::Value {
    model.as_object_mut().unwrap().remove("display_name");
    model
}

/// The model listings of the two fake servers.
fn listings(servers: &Servers) {
    servers.chatgpt.always(
        "GET",
        "/models",
        openai::catalog(vec![
            named(
                openai::catalog_model("gpt-6-luna", &["low", "medium"], Some("low"), 400_000),
                "GPT-6 Luna",
            ),
            // A model of the fixed table, whose capabilities the table gives.
            named(
                openai::catalog_model("gpt-5.6-sol", &["low", "max"], Some("low"), 372_000),
                "GPT-5.6 Sol",
            ),
            // Without a name, the slug is the name.
            unnamed(openai::catalog_model(
                "gpt-5.4-mini",
                &["low"],
                Some("low"),
                272_000,
            )),
        ]),
    );
    servers.grok.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [
                {
                    "model": "grok-4.7", "name": "Grok 4.7", "apiBackend": "responses",
                    "contextWindow": 512_000, "reasoningEfforts": ["low", "high"],
                },
                {
                    "model": "grok-4.6", "apiBackend": "responses", "contextWindow": 256_000,
                },
                // Outside the list the reference accepts.
                { "model": "grok-imagine", "apiBackend": "responses", "contextWindow": 1000 },
            ] }),
        ),
    );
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

/// A thread after a first turn on Anthropic.
async fn thread(env: &Env, servers: &Servers) -> ThreadId {
    servers.anthropic.reply(Reply::sse(
        common::anthropic::message_start("msg_1", 10)
            + &common::anthropic::text_block(0, &["Hi."])
            + &common::anthropic::message_end("end_turn", 2),
    ));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

fn source<'a>(catalog: &'a ModelCatalog, id: &str) -> &'a CatalogSource {
    catalog
        .sources
        .iter()
        .find(|source| source.id == id)
        .unwrap_or_else(|| panic!("no source {id} in {catalog:?}"))
}

fn models(source: &CatalogSource) -> Vec<(String, String)> {
    source
        .models
        .iter()
        .map(|model| (model.spec.to_string(), model.name.clone()))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_subscriptions_are_sources_named_as_the_reference_with_the_models_of_the_account() {
    let servers = Servers::start().await;
    let env = env(&servers).await;
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    signed_in(&env, &ProviderId::Grok, "at-grok");
    listings(&servers);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let chatgpt = source(&catalog, "chatgpt");
    assert_eq!(chatgpt.name, "ChatGPT Subscription");
    assert!(!chatgpt.agent);
    assert_eq!(
        models(chatgpt),
        [
            ("chatgpt/gpt-6-luna".to_owned(), "GPT-6 Luna".to_owned()),
            ("chatgpt/gpt-5.6-sol".to_owned(), "GPT-5.6 Sol".to_owned()),
            ("chatgpt/gpt-5.4-mini".to_owned(), "gpt-5.4-mini".to_owned()),
        ]
    );
    let grok = source(&catalog, "grok");
    assert_eq!(grok.name, "Grok");
    assert_eq!(
        models(grok),
        [
            ("grok/grok-4.7".to_owned(), "Grok 4.7".to_owned()),
            ("grok/grok-4.6".to_owned(), "grok-4.6".to_owned()),
        ]
    );
    assert_eq!(grok.models[0].context_window, Some(512_000));
    assert_eq!(source(&catalog, "anthropic").name, "Anthropic");
    // The account's token went to each listing, and no API key.
    let chatgpt_listing = &servers.chatgpt.fixed_requests()[0];
    assert_eq!(
        chatgpt_listing.header("authorization"),
        Some("Bearer at-chatgpt")
    );
    assert_eq!(
        chatgpt_listing.header("chatgpt-account-id"),
        Some("account-1")
    );
    let grok_listing = &servers.grok.fixed_requests()[0];
    assert_eq!(grok_listing.header("authorization"), Some("Bearer at-grok"));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_login_neither_subscription_is_a_source() {
    let servers = Servers::start().await;
    let env = env(&servers).await;
    listings(&servers);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let ids: Vec<&str> = catalog
        .sources
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(ids, ["anthropic"]);
    assert!(servers.chatgpt.fixed_requests().is_empty());
    assert!(servers.grok.fixed_requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_chosen_from_each_subscription_runs_the_next_turn_with_the_account() {
    let servers = Servers::start().await;
    let env = env(&servers).await;
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    signed_in(&env, &ProviderId::Grok, "at-grok");
    listings(&servers);
    let thread = thread(&env, &servers).await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    for (id, server, token) in [
        ("chatgpt", &servers.chatgpt, "Bearer at-chatgpt"),
        ("grok", &servers.grok, "Bearer at-grok"),
    ] {
        let chosen = source(&catalog, id).models[0].spec.clone();
        server.reply(responses_answer(&format!("Answer of {id}.")));

        let (events, outcome) = finish(
            env.runtime
                .prompt_thread(thread, Prompt::text("Go on").with_model(chosen.clone()))
                .await
                .unwrap()
                .started()
                .unwrap(),
        )
        .await;

        assert_eq!(
            outcome.turn.state,
            TurnState::Completed {
                stop: StopReason::EndTurn
            },
            "{outcome:?}"
        );
        assert_eq!(streamed_text(&events), format!("Answer of {id}."));
        let stream = server
            .requests()
            .into_iter()
            .find(|request| request.method == "POST" && request.path == "/responses")
            .unwrap_or_else(|| panic!("no turn on {id}"));
        assert_eq!(stream.header("authorization"), Some(token));
        assert_eq!(stream.json()["model"], chosen.model);
    }
}
