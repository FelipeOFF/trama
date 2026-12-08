//! The local model servers (#213, L145): when the app opens, the Trama looks for Ollama and LM
//! Studio on `localhost`, with a short deadline, confirms by each server's own API that it is
//! really that server, and lists its models in the selector without a declaration. The servers
//! are fakes on local test servers, at the ports the settings give.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::server::Ending;
use common::{Env, PATIENCE, Reply, TestServer, finish, wait_until};
use serde_json::{Value, json};
use trama_core::ThreadId;
use trama_core::{StopReason, TurnState};
use trama_runtime::{ModelCatalog, ModelSpec, Options, Prompt};

/// A thread with one turn on Anthropic, for the catalog of its selector.
async fn thread(env: &Env, server: &TestServer) -> ThreadId {
    server.always(
        "GET",
        "/v1/models",
        listing(vec![listed("claude-opus-5-5", 32_000)]),
    );
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 5),
    ));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(ModelSpec::new("anthropic", "claude-opus-5-5"));
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// The port of a test server.
fn port(server: &TestServer) -> u16 {
    server
        .base_url()
        .rsplit(':')
        .next()
        .unwrap()
        .parse()
        .unwrap()
}

/// The runtime that probes the local servers, with the instance's settings.
async fn env(server: &TestServer, settings: &Value) -> Env {
    let env = Env::with(server, |options: Options| {
        options.with_local_model_servers(true)
    })
    .await;
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    env
}

/// A fake Ollama with these models in `/api/tags`.
fn ollama(server: &TestServer, models: &[&str]) {
    server.always(
        "GET",
        "/api/version",
        Reply::json(200, json!({"version": "0.13.1"})),
    );
    let models: Vec<Value> = models
        .iter()
        .map(|name| {
            json!({
                "name": name,
                "model": name,
                "modified_at": "2026-12-01T10:00:00Z",
                "size": 2_019_393_189_u64,
                "digest": "a80c4f17acd55265feec403c7aef86be0c25983ab279d83f3bcd3abbcb5b8b72",
                "details": {"format": "gguf", "family": "llama", "parameter_size": "3.2B"}
            })
        })
        .collect();
    server.always(
        "GET",
        "/api/tags",
        Reply::json(200, json!({"models": models})),
    );
}

/// A fake LM Studio 0.4 with an LLM and an embedding model in `/api/v1/models`.
fn lm_studio(server: &TestServer) {
    server.always(
        "GET",
        "/api/v1/models",
        Reply::json(
            200,
            json!({"models": [
                {
                    "type": "llm",
                    "publisher": "google",
                    "key": "google/gemma-4-26b-a4b",
                    "display_name": "Gemma 4 26B A4B",
                    "architecture": "gemma4",
                    "size_bytes": 15_000_000_000_u64,
                    "loaded_instances": [],
                    "max_context_length": 131_072,
                    "format": "gguf"
                },
                {
                    "type": "embedding",
                    "publisher": "nomic-ai",
                    "key": "text-embedding-nomic-embed-text-v1.5",
                    "display_name": "Nomic Embed Text v1.5",
                    "size_bytes": 84_000_000,
                    "loaded_instances": [],
                    "max_context_length": 2048,
                    "format": "gguf"
                }
            ]}),
        ),
    );
}

/// The models of a source of the catalog, as `provider/model`, with their names.
fn models(catalog: &ModelCatalog, id: &str) -> Option<Vec<(String, String, Option<u64>)>> {
    let source = catalog.sources.iter().find(|source| source.id == id)?;
    Some(
        source
            .models
            .iter()
            .map(|model| {
                (
                    model.spec.to_string(),
                    model.name.clone(),
                    model.context_window,
                )
            })
            .collect(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn ollama_and_lm_studio_show_their_models_in_the_selector_without_a_declaration() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    let lm_studio_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest", "qwen3:8b"]);
    lm_studio(&lm_studio_server);
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": port(&ollama_server),
            "lm_studio_port": port(&lm_studio_server),
        }}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(
        models(&catalog, "ollama").unwrap(),
        [
            (
                "ollama/llama3.2:latest".to_owned(),
                "llama3.2:latest".to_owned(),
                None
            ),
            ("ollama/qwen3:8b".to_owned(), "qwen3:8b".to_owned(), None),
        ]
    );
    assert_eq!(
        models(&catalog, "lm-studio").unwrap(),
        [(
            "lm-studio/google/gemma-4-26b-a4b".to_owned(),
            "Gemma 4 26B A4B".to_owned(),
            Some(131_072)
        )],
        "the embedding model stays out"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_service_on_the_ports_is_not_a_model_server() {
    let server = TestServer::start().await;
    // An OpenAI-compatible service on Ollama's port, which has a version but no Ollama tags.
    let on_ollama_port = TestServer::start().await;
    on_ollama_port.always(
        "GET",
        "/api/version",
        Reply::json(200, json!({"version": "2.1.0"})),
    );
    on_ollama_port.always("GET", "/api/tags", Reply::text(404, "Not Found"));
    on_ollama_port.always(
        "GET",
        "/v1/models",
        Reply::json(
            200,
            json!({"object": "list", "data": [{"id": "gpt-4o", "object": "model"}]}),
        ),
    );
    // A service on LM Studio's port whose listing has models without LM Studio's fields.
    let on_lm_studio_port = TestServer::start().await;
    on_lm_studio_port.always(
        "GET",
        "/api/v1/models",
        Reply::json(
            200,
            json!({"models": [{"key": "some-model", "type": "llm"}]}),
        ),
    );
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": port(&on_ollama_port),
            "lm_studio_port": port(&on_lm_studio_port),
        }}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(models(&catalog, "ollama"), None);
    assert_eq!(models(&catalog, "lm-studio"), None);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("ollama", "gpt-4o")),
        )
        .await
        .unwrap_err();
    assert!(
        refused
            .to_string()
            .contains("o provider `ollama` não existe"),
        "{refused}"
    );
    assert!(
        on_ollama_port
            .fixed_requests()
            .iter()
            .all(|request| !request.path.starts_with("/v1")),
        "nothing goes to the service"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_on_a_local_model_confirms_the_server_without_waiting_for_the_opening() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    ollama_server.always(
        "GET",
        "/v1/models",
        Reply::json(
            200,
            json!({"object": "list", "data": [{"id": "llama3.2:latest", "object": "model"}]}),
        ),
    );
    ollama_server.reply(Reply::sse(
        common::chat::role()
            + &common::chat::content("Olá do Ollama.")
            + &common::chat::finish("stop")
            + &common::chat::done(),
    ));
    let env = env(
        &server,
        &json!({"local_models": {"ollama_port": port(&ollama_server)}}),
    )
    .await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("ollama", "llama3.2:latest")),
        )
        .await
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        },
        "{outcome:?}"
    );
    let asked = ollama_server.requests();
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0].path, "/v1/chat/completions");
    assert_eq!(asked[0].json()["model"], "llama3.2:latest");
}

/// A server that takes LM Studio's listing request and never answers it.
fn silent_lm_studio(server: &TestServer) {
    server.always(
        "GET",
        "/api/v1/models",
        Reply {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: Vec::new(),
            ending: Ending::Hang,
        },
    );
}

/// A port on `localhost` where nothing listens.
fn closed_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.local_addr().unwrap().port()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_closed_port_or_a_silent_server_does_not_hold_the_opening() {
    let server = TestServer::start().await;
    let silent = TestServer::start().await;
    silent_lm_studio(&silent);
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": closed_port(),
            "lm_studio_port": port(&silent),
            "probe_timeout_ms": 200,
        }}),
    )
    .await;
    let thread = thread(&env, &server).await;

    tokio::time::timeout(PATIENCE, env.runtime.detect_agents())
        .await
        .expect("the probe gave up after its deadline");
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(models(&catalog, "ollama"), None);
    assert_eq!(models(&catalog, "lm-studio"), None);
    assert_eq!(
        silent.fixed_requests().len(),
        1,
        "the probe asked the server"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_selector_does_not_wait_for_a_probe_that_is_still_running() {
    let server = TestServer::start().await;
    let silent = TestServer::start().await;
    silent_lm_studio(&silent);
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": closed_port(),
            "lm_studio_port": port(&silent),
            "probe_timeout_ms": 60_000,
        }}),
    )
    .await;
    let thread = thread(&env, &server).await;
    let runtime = env.runtime.clone();
    let detection = tokio::spawn(async move { runtime.detect_agents().await });
    wait_until("the probe asks LM Studio", async || {
        (!silent.fixed_requests().is_empty()).then_some(())
    })
    .await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert!(!detection.is_finished(), "the probe is still waiting");
    assert_eq!(models(&catalog, "lm-studio"), None);
    assert!(models(&catalog, "anthropic").is_some());
    detection.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_provider_on_the_same_port_stands_in_for_the_server_found() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    ollama_server.always(
        "GET",
        "/v1/models",
        Reply::json(
            200,
            json!({"object": "list", "data": [{"id": "llama3.2:latest", "object": "model"}]}),
        ),
    );
    let env = env(
        &server,
        &json!({
            "local_models": {"ollama_port": port(&ollama_server)},
            "providers": {"my-ollama": {
                "preset": "ollama",
                "base_url": format!("http://127.0.0.1:{}/v1", port(&ollama_server)),
            }},
        }),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert_eq!(models(&catalog, "ollama"), None, "listed once, as declared");
    assert_eq!(
        models(&catalog, "my-ollama").unwrap(),
        [(
            "my-ollama/llama3.2:latest".to_owned(),
            "llama3.2:latest".to_owned(),
            None
        )]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lm_studio_gets_the_persons_token() {
    let server = TestServer::start().await;
    let lm_studio_server = TestServer::start().await;
    lm_studio(&lm_studio_server);
    let base_url = server.base_url();
    let env = Env::with(&server, move |options: Options| {
        options
            .with_local_model_servers(true)
            .with_env(move |name| match name {
                "ANTHROPIC_API_KEY" => Some(common::KEY.to_owned()),
                "ANTHROPIC_BASE_URL" => Some(base_url.clone()),
                "LM_API_TOKEN" => Some("token-do-lm-studio".to_owned()),
                _ => None,
            })
    })
    .await;
    fs::write(
        env.runtime.instance().settings(),
        json!({"local_models": {
            "ollama_port": closed_port(),
            "lm_studio_port": port(&lm_studio_server),
        }})
        .to_string(),
    )
    .unwrap();
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert!(models(&catalog, "lm-studio").is_some());
    let asked = lm_studio_server.fixed_requests();
    assert_eq!(
        asked[0].header("authorization"),
        Some("Bearer token-do-lm-studio")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_stops_leaves_the_selector_at_the_next_probe() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    let env = env(
        &server,
        &json!({"local_models": {"ollama_port": port(&ollama_server), "lm_studio_port": closed_port()}}),
    )
    .await;
    let thread = thread(&env, &server).await;
    env.runtime.detect_agents().await;
    assert!(models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama").is_some());
    ollama_server.always("GET", "/api/tags", Reply::text(503, "stopping"));

    env.runtime.detect_agents().await;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(models(&catalog, "ollama"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_declared_with_the_servers_id_is_the_one_that_counts() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest", "qwen3:8b"]);
    ollama_server.always(
        "GET",
        "/v1/models",
        Reply::json(
            200,
            json!({"object": "list", "data": [{"id": "qwen3:8b", "object": "model"}]}),
        ),
    );
    let env = env(
        &server,
        &json!({
            "local_models": {"ollama_port": port(&ollama_server), "lm_studio_port": closed_port()},
            "providers": {"ollama": {
                "preset": "ollama",
                "base_url": format!("{}/v1", ollama_server.base_url()),
            }},
        }),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    let ids: Vec<&str> = catalog
        .sources
        .iter()
        .map(|source| source.id.as_str())
        .collect();
    assert_eq!(
        ids.iter().filter(|id| **id == "ollama").count(),
        1,
        "{ids:?}"
    );
    assert_eq!(
        models(&catalog, "ollama").unwrap(),
        [("ollama/qwen3:8b".to_owned(), "qwen3:8b".to_owned(), None)],
        "the declared provider's own listing"
    );
}
