//! O modelo padrão pela API do runtime (H17, H51): sem modelo pedido, da thread nem das settings,
//! vale o padrão do catálogo do primeiro provider com credencial, e a tabela local só quando o
//! catálogo falha ou vem vazio.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, copilot, finish, openai};
use serde_json::{Value, json};
use trama_core::{StopReason, Timestamp, TurnState};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::ModelSource;

/// Um ambiente com só estas variáveis e com estas settings na instância.
async fn env_with(server: &TestServer, variables: &[(&str, &str)], settings: &Value) -> Env {
    let variables: Vec<(String, String)> = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    let env = Env::with(server, move |options| {
        options.with_env(common::without_agent(move |name| {
            variables
                .iter()
                .find(|(variable, _)| variable == name)
                .map(|(_, value)| value.clone())
        }))
    })
    .await;
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    env
}

/// A runtime whose turns leave no summary (#180): the turn summary reads the catalog again
/// after the turn ends (#171), sooner or later than the test counts the listings.
async fn without_summaries(server: &TestServer) -> Env {
    let env = Env::new(server).await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "turn_summary": { "enabled": false } }).to_string(),
    )
    .unwrap();
    env
}

/// The listings the server got once the thread's title, which runs beside the turn (H19), is
/// done.
async fn listings(env: &Env, server: &TestServer) -> usize {
    env.runtime.wait_titles().await;
    server.fixed_requests().len()
}

/// O modelo padrão de uma thread nova no projeto, como `provider/model-id`.
async fn default_of(env: &Env) -> String {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let chosen = env
        .runtime
        .choose_model(opened.opened.workspace.id, None, None)
        .await
        .unwrap();
    assert_eq!(chosen.source, ModelSource::Default);
    chosen.spec.to_string()
}

/// As settings que apontam todos os providers da M3a para o servidor de teste.
fn all_on(server: &TestServer) -> Value {
    let url = server.base_url();
    json!({ "providers": {
        "openai": { "base_url": url, "catalog_url": url },
        "google": { "base_url": url },
        "copilot": { "github_url": url, "github_api_url": url },
        "openrouter": { "base_url": url },
        "opencode-go": {
            "base_url": url,
            "usage_url": format!("{url}/zen/go/v1/usage"),
            "catalog_url": format!("{url}/api.json"),
        },
    } })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_comes_from_the_catalog_and_the_turn_reads_the_catalog_once() {
    let server = TestServer::start().await;
    let env = without_summaries(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-6", 64_000),
            listed("claude-opus-5-5", 32_000),
        ]),
    );
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Olá"]) + &message_end("end_turn", 7),
    ));

    let default = default_of(&env).await;
    let listings_before_the_turn = server.fixed_requests().len();
    let (_, outcome) = finish(env.start("Oi").await).await;
    let read = listings(&env, &server).await;

    assert_eq!(default, "anthropic/claude-opus-6");
    assert_eq!(outcome.turn.model.model_id, "claude-opus-6");
    let request = server.requests()[0].json();
    assert_eq!(request["model"], "claude-opus-6");
    assert_eq!(request["max_tokens"], 64_000);
    assert_eq!(read, listings_before_the_turn + 1);
}

/// Um modelo da listagem da Anthropic na linha dada.
fn in_line(id: &str, line: &str) -> Value {
    let mut model = listed(id, 32_000);
    model["line"] = json!(line);
    model
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_of_anthropic_is_the_newest_opus_even_when_a_smaller_line_is_newer() {
    let default_with = |models: Vec<Value>| async move {
        let server = TestServer::start().await;
        let env = Env::new(&server).await;
        server.always("GET", "/v1/models", listing(models));
        default_of(&env).await
    };

    let defaults = [
        default_with(vec![
            in_line("claude-haiku-6", "haiku"),
            in_line("claude-opus-6", "opus"),
            in_line("claude-opus-5-5", "opus"),
        ])
        .await,
        default_with(vec![
            listed("claude-haiku-6", 32_000),
            listed("claude-fable-6", 32_000),
            listed("claude-opus-5-5", 32_000),
        ])
        .await,
        default_with(vec![
            in_line("claude-haiku-6", "haiku"),
            in_line("claude-orion-1", "opus"),
            in_line("claude-opus-5-5", "opus"),
        ])
        .await,
        default_with(vec![
            in_line("claude-haiku-6", "haiku"),
            in_line("claude-sonnet-6", "sonnet"),
        ])
        .await,
    ];

    assert_eq!(
        defaults,
        [
            "anthropic/claude-opus-6",
            "anthropic/claude-opus-5-5",
            "anthropic/claude-orion-1",
            "anthropic/claude-haiku-6",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_is_the_model_the_catalog_marks() {
    let server = TestServer::start().await;
    let env = env_with(
        &server,
        &[("GH_COPILOT_TOKEN", "token-copilot")],
        &all_on(&server),
    )
    .await;
    let mut marked = copilot::listed("claude-opus-6", &["/chat/completions"]);
    marked["is_chat_default"] = json!(true);
    server.reply(copilot::endpoint(&server.base_url()));
    server.reply(copilot::models(vec![
        copilot::listed("gpt-6-mini", &["/chat/completions"]),
        marked,
    ]));

    assert_eq!(default_of(&env).await, "copilot/claude-opus-6");
}

/// Guarda um login do Grok válido por uma hora nas credenciais da instância.
fn signed_in_to_grok(env: &Env) {
    let expires = Timestamp::from_millis(common::START.as_millis() + 3_600_000_000_000);
    let tokens = OAuthTokens::new("rt-guardado").with_access("at-grok", Some(expires));
    Credentials::new(env.runtime.instance().dir(), env.keys.clone())
        .set(&ProviderId::Grok, Credential::OAuth(tokens))
        .unwrap();
}

/// Um modelo da listagem do Gemini, que conversa e informa os dois limites.
fn gemini_listed(id: &str) -> Value {
    json!({
        "name": format!("models/{id}"), "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536,
        "supportedGenerationMethods": ["generateContent"]
    })
}

/// Um modelo da listagem do proxy do Grok, na Responses.
fn grok_listed(id: &str) -> Value {
    json!({ "model": id, "apiBackend": "responses", "contextWindow": 256_000 })
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_listing_without_order_the_default_is_the_newest_model_of_the_main_family() {
    let openai_server = TestServer::start().await;
    let openai = env_with(
        &openai_server,
        &[("OPENAI_API_KEY", "chave-openai")],
        &all_on(&openai_server),
    )
    .await;
    openai_server.reply(openai::listing(&[
        "text-embedding-3-large",
        "gpt-5.4-mini",
        "gpt-5.7-mini",
        "o5",
        "gpt-5.7",
        "gpt-5.5",
        "gpt-image-2",
    ]));
    openai_server.reply(openai::catalog(vec![]));
    let outside_server = TestServer::start().await;
    let outside = env_with(
        &outside_server,
        &[("OPENAI_API_KEY", "chave-openai")],
        &all_on(&outside_server),
    )
    .await;
    outside_server.reply(openai::listing(&["o5", "text-embedding-3-large"]));
    outside_server.reply(openai::catalog(vec![]));
    let google_server = TestServer::start().await;
    let google = env_with(
        &google_server,
        &[("GEMINI_API_KEY", "chave-gemini")],
        &all_on(&google_server),
    )
    .await;
    let gemini: Vec<Value> = [
        "gemini-3.6-flash",
        "gemini-2.5-pro",
        "gemini-3.5-pro-preview",
        "gemini-3.5-pro",
        "gemini-3.1-pro-preview",
    ]
    .into_iter()
    .map(gemini_listed)
    .collect();
    google_server.reply(Reply::json(200, json!({ "models": gemini })));
    let openrouter_server = TestServer::start().await;
    let openrouter = env_with(
        &openrouter_server,
        &[("OPENROUTER_API_KEY", "chave-or")],
        &all_on(&openrouter_server),
    )
    .await;
    let routed: Vec<Value> = [
        "mistralai/mistral-nova",
        "anthropic/claude-opus-5.5",
        "anthropic/claude-sonnet-6",
        "anthropic/claude-opus-6",
    ]
    .into_iter()
    .map(|id| json!({ "id": id }))
    .collect();
    openrouter_server.reply(Reply::json(200, json!({ "data": routed })));
    let grok_server = TestServer::start().await;
    let settings = json!({ "providers": { "grok": { "base_url": grok_server.base_url() } } });
    let grok = env_with(&grok_server, &[], &settings).await;
    signed_in_to_grok(&grok);
    let listed: Vec<Value> = ["grok-4.5", "grok-4.7", "grok-4.6"]
        .into_iter()
        .map(grok_listed)
        .collect();
    grok_server.reply(Reply::json(200, json!({ "data": listed })));

    let defaults = [
        default_of(&openai).await,
        default_of(&outside).await,
        default_of(&google).await,
        default_of(&openrouter).await,
        default_of(&grok).await,
    ];

    assert_eq!(
        defaults,
        [
            "openai/gpt-5.7",
            "openai/o5",
            "google/gemini-3.5-pro",
            "openrouter/anthropic/claude-opus-6",
            "grok/grok-4.7",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_or_failing_catalog_leaves_the_default_of_the_local_table() {
    let server = TestServer::start().await;
    let empty = Env::new(&server).await;
    server.always("GET", "/v1/models", listing(vec![]));
    let failing_server = TestServer::start().await;
    let failing = env_with(
        &failing_server,
        &[("OPENROUTER_API_KEY", "chave-or")],
        &all_on(&failing_server),
    )
    .await;
    failing_server.reply(Reply::json(500, json!({ "error": "fora do ar" })));

    let defaults = [default_of(&empty).await, default_of(&failing).await];

    assert_eq!(
        defaults,
        [
            "anthropic/claude-opus-5-5",
            "openrouter/anthropic/claude-opus-5.5"
        ]
    );
    assert_eq!(failing_server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_with_an_empty_catalog_uses_the_default_of_the_local_table() {
    let server = TestServer::start().await;
    let env = without_summaries(&server).await;
    server.always("GET", "/v1/models", listing(vec![]));
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Olá"]) + &message_end("end_turn", 7),
    ));

    let (_, outcome) = finish(env.start("Oi").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.model.model_id, "claude-opus-5-5");
    let request = server.requests()[0].json();
    assert_eq!(request["model"], "claude-opus-5-5");
    // The turn reads the empty catalog once, and does not read it again to refuse the model.
    assert_eq!(listings(&env, &server).await, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_that_does_not_chat_is_never_the_default() {
    let openai_server = TestServer::start().await;
    let openai = env_with(
        &openai_server,
        &[("OPENAI_API_KEY", "chave-openai")],
        &all_on(&openai_server),
    )
    .await;
    openai_server.reply(openai::listing(&["text-embedding-3-large", "o5"]));
    openai_server.reply(openai::catalog(vec![]));
    let only_server = TestServer::start().await;
    let only = env_with(
        &only_server,
        &[("OPENAI_API_KEY", "chave-openai")],
        &all_on(&only_server),
    )
    .await;
    only_server.reply(openai::listing(&["text-embedding-3-large", "gpt-image-2"]));
    only_server.reply(openai::catalog(vec![]));
    let grok_server = TestServer::start().await;
    let settings = json!({ "providers": { "grok": { "base_url": grok_server.base_url() } } });
    let grok = env_with(&grok_server, &[], &settings).await;
    signed_in_to_grok(&grok);
    let listed = vec![grok_listed("grok-2-image")];
    grok_server.reply(Reply::json(200, json!({ "data": listed })));

    let defaults = [
        default_of(&openai).await,
        default_of(&only).await,
        default_of(&grok).await,
    ];

    assert_eq!(
        defaults,
        ["openai/o5", "openai/gpt-5.6-sol", "grok/grok-4.6"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_default_comes_from_the_first_provider_with_a_credential() {
    let default_with = |variables: &'static [(&'static str, &'static str)]| async move {
        // Sem roteiro, cada catálogo falha, e o padrão de cada provider é o da tabela local.
        let server = TestServer::start().await;
        let env = env_with(&server, variables, &all_on(&server)).await;
        let default = default_of(&env).await;
        (
            default,
            server.requests().len() + server.fixed_requests().len(),
        )
    };

    let defaults = [
        default_with(&[]).await,
        default_with(&[("OPENROUTER_API_KEY", "k"), ("GEMINI_API_KEY", "k")]).await,
        default_with(&[("OPENROUTER_API_KEY", "k"), ("GH_COPILOT_TOKEN", "k")]).await,
        default_with(&[("OPENCODE_GO_API_KEY", "k"), ("OPENAI_API_KEY", "k")]).await,
        default_with(&[("OPENCODE_GO_API_KEY", "k")]).await,
    ];

    let defaults: Vec<(&str, bool)> = defaults
        .iter()
        .map(|(default, requests)| (default.as_str(), *requests > 0))
        .collect();
    assert_eq!(
        defaults,
        [
            ("anthropic/claude-opus-5-5", false),
            ("google/gemini-3.1-pro-preview", true),
            ("copilot/claude-opus-5.5", true),
            ("openai/gpt-5.6-sol", true),
            ("opencode-go/kimi-k3", true),
        ]
    );
}
