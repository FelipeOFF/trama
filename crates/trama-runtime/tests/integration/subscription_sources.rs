//! The "`ChatGPT` Subscription" and "Grok" sources of the native agent (#226): with the account's
//! login stored, each one is a source of the model selector, named as the reference names it,
//! with the models its fake server lists, and a model chosen from it runs the next turn.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::login::tokens;
use common::{Env, Reply, TestServer, finish, openai, streamed_text};
use serde_json::json;
use trama_core::{Effort, StopReason, ThreadId, Timestamp, TurnState};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::{
    CatalogSource, CostQuality, ModelCatalog, Prompt, Settings, SettingsError, SettingsScope,
    UsageGrouping,
};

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
async fn env(servers: &Servers, issuer_overrides: Option<[String; 2]>) -> Env {
    let anthropic = servers.anthropic.base_url();
    let env = Env::with(&servers.anthropic, |options| {
        options.with_env(common::without_agent(move |name| match name {
            "ANTHROPIC_API_KEY" => Some("sk-ant-test".to_owned()),
            "ANTHROPIC_BASE_URL" => Some(anthropic.clone()),
            "TRAMA_DISABLE_OPENAI_WEBSOCKET" => Some("1".to_owned()),
            "TRAMA_CHATGPT_ISSUER" => issuer_overrides.as_ref().map(|urls| urls[0].clone()),
            "TRAMA_GROK_ISSUER" => issuer_overrides.as_ref().map(|urls| urls[1].clone()),
            _ => None,
        }))
    })
    .await;
    let settings = json!({ "providers": {
        "chatgpt": { "base_url": servers.chatgpt.base_url(), "issuer": servers.anthropic.base_url() },
        "grok": { "base_url": servers.grok.base_url(), "issuer": servers.anthropic.base_url() },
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
    let env = env(&servers, None).await;
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    signed_in(&env, &ProviderId::Grok, "at-grok");
    listings(&servers);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    // The subscriptions come before the keys, as the reference's source pane (L183).
    let ids: Vec<&str> = catalog
        .sources
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(ids, ["chatgpt", "grok", "anthropic"]);
    let chatgpt = source(&catalog, "chatgpt");
    assert_eq!(chatgpt.name, "ChatGPT Subscription");
    // The effort menu lists the levels of the fixed table (F30).
    let sol = &chatgpt.models[1];
    assert_eq!(
        sol.efforts,
        [
            Effort::Low,
            Effort::Medium,
            Effort::High,
            Effort::XHigh,
            Effort::Max
        ]
    );
    assert_eq!(sol.default_effort, Some(Effort::Low));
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
    let env = env(&servers, None).await;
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
async fn the_other_builtin_sources_keep_their_ids_and_show_the_reference_names() {
    let servers = Servers::start().await;
    let env = env(&servers, None).await;
    let thread = thread(&env, &servers).await;
    let url = servers.chatgpt.base_url();
    let settings = json!({ "providers": {
        "openai": { "base_url": url, "catalog_url": url },
        "google": { "base_url": url },
        "copilot": { "github_url": url, "github_api_url": url },
        "openrouter": { "base_url": url },
        "opencode-go": { "base_url": url, "catalog_url": url, "usage_url": url },
        "opencode": { "base_url": url, "catalog_url": url },
    } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    servers
        .chatgpt
        .always("POST", "/graphql", common::copilot::endpoint(&url));
    let providers = [
        (ProviderId::OpenAi, "openai", "OpenAI"),
        (ProviderId::Google, "google", "Google AI"),
        (ProviderId::Copilot, "copilot", "GitHub Copilot Chat"),
        (ProviderId::OpenRouter, "openrouter", "OpenRouter"),
        (ProviderId::OpenCodeGo, "opencode-go", "OpenCode Go"),
        (ProviderId::OpenCodeZen, "opencode", "OpenCode Zen"),
    ];
    let credentials = Credentials::new(env.runtime.instance().dir(), env.keys.clone());
    for (provider, ..) in &providers {
        credentials
            .set(provider, Credential::api_key("sk-local"))
            .unwrap();
    }

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let ids: Vec<&str> = catalog
        .sources
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(
        ids,
        [
            "copilot",
            "opencode-go",
            "anthropic",
            "openai",
            "google",
            "openrouter",
            "opencode"
        ]
    );
    for (_, id, name) in providers {
        let source = source(&catalog, id);
        assert_eq!(source.name, name, "{id}");
        assert!(!source.agent, "{id}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_chosen_from_each_subscription_runs_the_next_turn_with_the_account() {
    let servers = Servers::start().await;
    let env = env(&servers, None).await;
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

#[tokio::test(flavor = "multi_thread")]
async fn subscription_refresh_uses_the_login_issuer_or_the_environment_for_legacy_tokens() {
    let servers = Servers::start().await;
    let original_issuer = TestServer::start().await;
    let grok_issuer = servers.grok.base_url();
    let chatgpt_override = servers.chatgpt.base_url();
    let env = env(&servers, Some([chatgpt_override, grok_issuer])).await;
    let credentials = Credentials::new(env.runtime.instance().dir(), env.keys.clone());
    let chatgpt = OAuthTokens::new("rt-chatgpt").with_issuer(original_issuer.base_url());
    credentials
        .set(&ProviderId::ChatGpt, Credential::OAuth(chatgpt))
        .unwrap();
    let grok = OAuthTokens::new("rt-grok");
    credentials
        .set(&ProviderId::Grok, Credential::OAuth(grok))
        .unwrap();
    original_issuer.always(
        "POST",
        "/oauth/token",
        tokens("at-chatgpt", None, Some(3600)),
    );
    servers
        .grok
        .always("POST", "/oauth2/token", tokens("at-grok", None, Some(3600)));
    listings(&servers);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert!(!source(&catalog, "chatgpt").models.is_empty());
    assert!(!source(&catalog, "grok").models.is_empty());
    assert_eq!(
        original_issuer.fixed_requests()[0].form()["refresh_token"],
        "rt-chatgpt"
    );
    let requests = servers.grok.fixed_requests();
    let renewal = requests
        .iter()
        .find(|request| request.path == "/oauth2/token")
        .unwrap();
    assert_eq!(renewal.form()["refresh_token"], "rt-grok");
    assert!(
        servers
            .anthropic
            .requests()
            .iter()
            .all(|request| !request.path.contains("oauth"))
    );
}

/// A runtime whose `grok` provider talks to the fake proxy and to the fake xAI public API, with
/// `XAI_API_KEY` in the environment when given (L181).
async fn env_with_key(servers: &Servers, xai: &TestServer, key: Option<&'static str>) -> Env {
    let anthropic = servers.anthropic.base_url();
    let env = Env::with(&servers.anthropic, |options| {
        options.with_env(common::without_agent(move |name| match name {
            "ANTHROPIC_API_KEY" => Some("sk-ant-test".to_owned()),
            "ANTHROPIC_BASE_URL" => Some(anthropic.clone()),
            "XAI_API_KEY" => key.map(str::to_owned),
            _ => None,
        }))
    })
    .await;
    let settings = json!({ "providers": { "grok": {
        "base_url": servers.grok.base_url(),
        "api_url": xai.base_url(),
        "issuer": servers.anthropic.base_url(),
    } }, "models": { "grok/grok-4.7": { "pricing": {
        "input": 2, "output": 6, "since": "2025-01-01",
    } } } });
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    env
}

/// The models the xAI public API lists (`GET /v1/models`).
fn xai_listing(xai: &TestServer) {
    xai.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "object": "list", "data": [{
                "id": "grok-4.7", "object": "model", "context_length": 2_000_000,
                "completion_text_token_price": 80_000,
                "capabilities": { "reasoning_effort": ["low", "high"], "default_reasoning_effort": "high" },
            }] }),
        ),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_login_the_xai_key_makes_grok_a_source_on_the_public_api() {
    let servers = Servers::start().await;
    let xai = TestServer::start().await;
    let env = env_with_key(&servers, &xai, Some("xai-test-key")).await;
    xai_listing(&xai);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let grok = source(&catalog, "grok");
    assert_eq!(grok.name, "Grok");
    assert_eq!(
        models(grok),
        [("grok/grok-4.7".to_owned(), "grok-4.7".to_owned())]
    );
    xai.reply(responses_answer("Answer of the key."));
    let (events, outcome) = finish(
        env.runtime
            .prompt_thread(
                thread,
                Prompt::text("Go on").with_model(grok.models[0].spec.clone()),
            )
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
    assert_eq!(streamed_text(&events), "Answer of the key.");
    let turn = xai
        .requests()
        .into_iter()
        .find(|request| request.method == "POST" && request.path == "/responses")
        .unwrap();
    assert_eq!(turn.header("authorization"), Some("Bearer xai-test-key"));
    assert!(servers.grok.requests().is_empty(), "nothing on the proxy");

    let report = env
        .runtime
        .usage_report(1, UsageGrouping::Provider)
        .await
        .unwrap();
    let grok = report
        .groups
        .iter()
        .find(|group| group.key == "grok")
        .unwrap();
    let [cost] = grok.totals.costs.as_slice() else {
        panic!("expected a priced Grok request: {grok:?}");
    };
    assert_eq!(cost.qualities, [CostQuality::Calculated].into());
    assert!((cost.amount - 0.000_018).abs() < 1e-12);

    let report = env
        .runtime
        .thread_usage_report(thread, Some(1))
        .await
        .unwrap();
    let grok = report
        .groups
        .iter()
        .find(|group| group.model.as_deref() == Some("xai/grok-4.7"))
        .unwrap();
    assert_eq!(
        grok.totals.costs[0].qualities,
        [CostQuality::Calculated].into()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_login_and_the_xai_key_grok_lists_and_runs_on_the_subscription() {
    let servers = Servers::start().await;
    let xai = TestServer::start().await;
    let env = env_with_key(&servers, &xai, Some("xai-test-key")).await;
    signed_in(&env, &ProviderId::Grok, "at-grok");
    listings(&servers);
    xai_listing(&xai);
    let thread = thread(&env, &servers).await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let grok = source(&catalog, "grok");
    assert_eq!(grok.models[0].name, "Grok 4.7", "the proxy's listing");
    servers
        .grok
        .reply(responses_answer("Answer of the subscription."));
    let (events, _) = finish(
        env.runtime
            .prompt_thread(
                thread,
                Prompt::text("Go on").with_model(grok.models[0].spec.clone()),
            )
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    assert_eq!(streamed_text(&events), "Answer of the subscription.");
    assert!(xai.requests().is_empty(), "the key is not used");

    let report = env
        .runtime
        .usage_report(1, UsageGrouping::Provider)
        .await
        .unwrap();
    let grok = report
        .groups
        .iter()
        .find(|group| group.key == "grok")
        .unwrap();
    assert_eq!(
        grok.totals.costs[0].qualities,
        [CostQuality::ApiEquivalent, CostQuality::Estimate].into(),
    );
}

#[test]
fn only_instance_settings_can_choose_where_the_xai_key_goes() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("settings.json");
    fs::write(
        &file,
        r#"{"providers":{"grok":{"api_url":"http://localhost:9999/v1"}}}"#,
    )
    .unwrap();

    let key = "providers.grok.api_url";
    assert!(matches!(
        Settings::load([(SettingsScope::Workspace, &file)]),
        Err(SettingsError::Invalid { key: invalid, .. }) if invalid == key
    ));
    assert_eq!(
        Settings::load([(SettingsScope::Instance, &file)])
            .unwrap()
            .get::<String>(key)
            .unwrap()
            .as_deref(),
        Some("http://localhost:9999/v1"),
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_model_of_a_provider_comes_from_its_catalog_once_signed_in() {
    let servers = Servers::start().await;
    let env = env(&servers, None).await;
    servers.chatgpt.always(
        "GET",
        "/models",
        openai::catalog(vec![named(
            openai::catalog_model("gpt-6-luna", &["low", "medium"], Some("low"), 400_000),
            "GPT-6 Luna",
        )]),
    );

    assert!(
        env.runtime
            .provider_default_model("chatgpt")
            .await
            .unwrap()
            .is_none(),
        "without the login, the provider gives no model"
    );
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");

    assert_eq!(
        env.runtime
            .provider_default_model("chatgpt")
            .await
            .unwrap()
            .unwrap()
            .to_string(),
        "chatgpt/gpt-6-luna"
    );
}
