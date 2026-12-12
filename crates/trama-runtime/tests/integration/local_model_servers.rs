//! The local model servers (#213, L145): when the app opens, the Trama looks for Ollama and LM
//! Studio on `localhost`, with a short deadline, confirms by each server's own API that it is
//! really that server, and lists its models in the selector without a declaration. The servers
//! are fakes on local test servers, at the ports the settings give.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::server::Ending;
use common::{Env, PATIENCE, Piece, Reply, TestServer, finish, wait_until};
use serde_json::{Value, json};
use tokio::sync::Notify;
use trama_core::ThreadId;
use trama_core::{StopReason, TurnState};
use trama_llm::credentials::ProviderId;
use trama_runtime::{ModelCatalog, ModelSpec, Options, Prompt, auth::Auth};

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
    let (_, outcome) = finish(handle).await;
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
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
    let mut settings = settings.clone();
    let ports = settings["local_models"].as_object_mut().unwrap();
    ports
        .entry("ollama_port")
        .or_insert_with(|| json!(closed_port()));
    ports
        .entry("lm_studio_port")
        .or_insert_with(|| json!(closed_port()));
    ports.entry("probe_timeout_ms").or_insert(json!(10_000));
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
    server.always(
        "POST",
        "/api/show",
        Reply::json(200, json!({"capabilities": ["completion"]})),
    );
}

/// A fake LM Studio 0.4 with an LLM and an embedding model in `/api/v1/models`.
fn lm_studio(server: &TestServer) {
    server.always("GET", "/api/v1/models", Reply::json(200, lm_listing()));
}

fn lm_listing() -> Value {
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
    ]})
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
    on_ollama_port.always(
        "GET",
        "/api/tags",
        Reply::json(200, json!({"models": [{"name": "gpt-4o"}]})),
    );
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
            json!({"models": [{"key": "some-model", "type": "llm", "publisher": ""}]}),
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
    assert!(on_ollama_port.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn changing_the_port_requires_confirmation_at_the_new_address() {
    let server = TestServer::start().await;
    let original = TestServer::start().await;
    let replacement = TestServer::start().await;
    ollama(&original, &["llama3.2:latest"]);
    replacement.always("GET", "/api/version", Reply::text(404, "Not Found"));
    replacement.always(
        "GET",
        "/v1/models",
        Reply::json(200, json!({"data": [{"id": "llama3.2:latest"}]})),
    );
    let mut settings = json!({"local_models": {
        "ollama_port": port(&original), "lm_studio_port": closed_port(), "probe_timeout_ms": 10_000,
    }});
    let env = env(&server, &settings).await;
    let thread = thread(&env, &server).await;
    env.runtime.detect_agents().await;
    assert!(models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama").is_some());

    settings["local_models"]["ollama_port"] = json!(port(&replacement));
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let error = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("ollama", "llama3.2:latest")),
        )
        .await
        .unwrap_err();

    assert!(error.to_string().contains("o provider `ollama` não existe"));
    assert_eq!(
        models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama"),
        None
    );
    let requests = replacement.fixed_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/api/version");
    assert!(replacement.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_late_probe_on_an_old_port_cannot_remove_the_new_catalog() {
    let server = TestServer::start().await;
    let old = TestServer::start().await;
    let new = TestServer::start().await;
    let release = Arc::new(Notify::new());
    old.always(
        "GET",
        "/api/version",
        Reply::text(200, "")
            .then(Piece::Wait(release.clone()))
            .then(Piece::Bytes(br#"{"version": null}"#.to_vec())),
    );
    ollama(&new, &["llama3.2:latest"]);
    new.reply(Reply::sse(
        common::chat::role()
            + &common::chat::content("Oi.")
            + &common::chat::finish("stop")
            + &common::chat::done(),
    ));
    let mut settings = json!({"local_models": {
        "ollama_port": port(&old), "lm_studio_port": closed_port(), "probe_timeout_ms": 60_000,
    }});
    let env = env(&server, &settings).await;
    let thread = thread(&env, &server).await;
    let runtime = env.runtime.clone();
    let detection = tokio::spawn(async move { runtime.detect_agents().await });
    wait_until("the probe reaches the old port", async || {
        (!old.fixed_requests().is_empty()).then_some(())
    })
    .await;

    settings["local_models"]["ollama_port"] = json!(port(&new));
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let spec = ModelSpec::new("ollama", "llama3.2:latest");
    let turn = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(spec.clone()),
        )
        .await
        .unwrap();
    let (_, outcome) = finish(turn).await;
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert!(!detection.is_finished());

    release.notify_one();
    tokio::time::timeout(PATIENCE, detection)
        .await
        .unwrap()
        .unwrap();

    assert!(
        env.runtime
            .model_catalog(thread)
            .await
            .unwrap()
            .find(&spec)
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_chunked_catalog_above_the_size_limit_is_ignored() {
    let server = TestServer::start().await;
    let oversized = TestServer::start().await;
    let listing = json!({"models": [{
        "key": "chat-model", "type": "llm", "publisher": "publisher", "display_name": "Chat model",
    }]});
    oversized.always(
        "GET",
        "/api/v1/models",
        Reply::json(200, listing).then(Piece::Bytes(vec![b' '; 1024 * 1024])),
    );
    let env = env(
        &server,
        &json!({"local_models": {"lm_studio_port": port(&oversized)}}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;

    assert_eq!(
        models(
            &env.runtime.model_catalog(thread).await.unwrap(),
            "lm-studio"
        ),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ollama_does_not_offer_an_embedding_model_with_a_chat_like_name() {
    let server = TestServer::start().await;
    let embedding = TestServer::start().await;
    ollama(&embedding, &["office-assistant:latest"]);
    embedding.always(
        "POST",
        "/api/show",
        Reply::json(200, json!({"capabilities": ["embedding"]})),
    );
    let env = env(
        &server,
        &json!({"local_models": {"ollama_port": port(&embedding)}}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;

    assert_eq!(
        models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama"),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn automatic_discovery_and_turns_do_not_follow_redirects() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    let other_origin = TestServer::start().await;
    let location = |path| format!("{}{path}", other_origin.base_url());
    ollama_server.always(
        "GET",
        "/api/version",
        Reply::text(307, "").header("location", &location("/api/version")),
    );
    ollama(&other_origin, &["llama3.2:latest"]);
    let env = env(
        &server,
        &json!({"local_models": {"ollama_port": port(&ollama_server)}}),
    )
    .await;
    let thread = thread(&env, &server).await;
    env.runtime.detect_agents().await;
    assert_eq!(
        models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama"),
        None
    );
    assert!(other_origin.fixed_requests().is_empty());

    ollama(&ollama_server, &["llama3.2:latest"]);
    ollama_server.always(
        "GET",
        "/v1/models",
        Reply::json(200, json!({"data": [{"id": "llama3.2:latest"}]})),
    );
    ollama_server.always(
        "POST",
        "/v1/chat/completions",
        Reply::text(307, "").header("location", &location("/v1/chat/completions")),
    );
    other_origin.always(
        "POST",
        "/v1/chat/completions",
        Reply::text(400, "wrong origin"),
    );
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

    assert!(matches!(outcome.turn.state, TurnState::Failed { .. }));
    assert!(other_origin.fixed_requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_on_a_local_model_confirms_the_server_without_waiting_for_the_opening() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    ollama_server.always(
        "GET",
        "/v1/models",
        Reply::text(404, "Use the native catalog"),
    );
    ollama_server.reply(Reply::sse(
        common::chat::role()
            + &common::chat::content("Olá do Ollama.")
            + &common::chat::finish("stop")
            + &common::chat::done(),
    ));
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": port(&ollama_server), "lm_studio_port": closed_port(),
        }}),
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
    assert!(
        ollama_server
            .fixed_requests()
            .iter()
            .all(|request| request.path != "/v1/models"),
        "the native catalog already resolved the model"
    );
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
            "probe_timeout_ms": 10_000,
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
    let runtime = env.runtime.clone();
    let detection = tokio::spawn(async move { runtime.detect_agents().await });
    wait_until("the probe asks LM Studio", async || {
        (!silent.fixed_requests().is_empty()).then_some(())
    })
    .await;

    let catalog = tokio::time::timeout(PATIENCE, async {
        let thread = thread(&env, &server).await;
        env.runtime.model_catalog(thread).await.unwrap()
    })
    .await
    .expect("the ordinary first turn and lookup finish while the probe is pending");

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
    assert!(
        ollama_server
            .fixed_requests()
            .iter()
            .all(|request| !request.path.starts_with("/api/"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_agent_claims_its_id_even_after_the_local_server_was_confirmed() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    let mut settings = json!({"local_models": {
        "ollama_port": port(&ollama_server), "lm_studio_port": closed_port(), "probe_timeout_ms": 10_000,
    }});
    let env = env(&server, &settings).await;
    let thread = thread(&env, &server).await;
    env.runtime.detect_agents().await;
    assert!(models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama").is_some());

    settings["agents"] = json!({"ollama": {"command": "false", "enabled": false}});
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();

    assert_eq!(
        models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama"),
        None
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lm_studio_gets_the_persons_token() {
    let server = TestServer::start().await;
    let lm_studio_server = TestServer::start().await;
    lm_studio_server.reply(Reply::text(401, "authentication required"));
    lm_studio_server.reply(Reply::json(200, lm_listing()));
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
            "probe_timeout_ms": 10_000,
        }})
        .to_string(),
    )
    .unwrap();
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();

    assert!(models(&catalog, "lm-studio").is_some());
    let asked = lm_studio_server.requests();
    assert_eq!(asked.len(), 2);
    assert_eq!(asked[0].header("authorization"), None);
    assert_eq!(
        asked[1].header("authorization"),
        Some("Bearer token-do-lm-studio")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_declared_lm_studio_keeps_its_stored_key_at_the_declared_address() {
    let server = TestServer::start().await;
    let local = TestServer::start().await;
    let declared = TestServer::start().await;
    local.always(
        "GET",
        "/api/v1/models",
        Reply::text(401, "authentication required"),
    );
    declared.always(
        "GET",
        "/v1/models",
        Reply::json(200, json!({"data": [{"id": "chat-model"}]})),
    );
    let env = env(&server, &json!({"local_models": {"lm_studio_port": port(&local)},
        "providers": {"lm-studio": {"preset": "lm_studio", "base_url": format!("{}/v1", declared.base_url())}}
    })).await;
    let options = Options::default()
        .with_key_source(env.keys.clone())
        .with_env(|_| None);
    Auth::new(env.runtime.instance().clone(), &options)
        .store_key(
            &ProviderId::Custom("lm-studio".to_owned()),
            "fixture-stored-token",
        )
        .await
        .unwrap();

    env.runtime.detect_agents().await;

    assert!(local.fixed_requests().is_empty());
    let requests = declared.fixed_requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer fixture-stored-token")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lm_studio_uses_the_loaded_instance_identifier_and_context() {
    let server = TestServer::start().await;
    let lm = TestServer::start().await;
    let mut listing = lm_listing();
    listing["models"][0]["loaded_instances"] = json!([
        {"id": "my-chat", "config": {"context_length": 8_192}},
        {"id": "google/gemma-4-26b-a4b", "config": {"context_length": 16_384}},
    ]);
    lm.always("GET", "/api/v1/models", Reply::json(200, listing));
    lm.reply(Reply::sse(
        common::chat::role()
            + &common::chat::content("Oi.")
            + &common::chat::finish("stop")
            + &common::chat::done(),
    ));
    let env = env(
        &server,
        &json!({"local_models": {"lm_studio_port": port(&lm)}}),
    )
    .await;
    let thread = thread(&env, &server).await;
    env.runtime.detect_agents().await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    let spec = ModelSpec::new("lm-studio", "my-chat");
    assert_eq!(catalog.find(&spec).unwrap().context_window, Some(8_192));
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let turn = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(spec),
        )
        .await
        .unwrap();
    let (_, outcome) = finish(turn).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert_eq!(lm.requests()[0].json()["model"], "my-chat");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_older_lm_studio_lists_chat_models_on_its_native_endpoint() {
    let server = TestServer::start().await;
    let lm = TestServer::start().await;
    lm.always("GET", "/api/v1/models", Reply::text(404, "Not Found"));
    lm.always("GET", "/api/v0/models", Reply::json(200, json!({"object": "list", "data": [
        {"id": "vision", "type": "vlm", "publisher": "lmstudio-community", "max_context_length": 32_768},
        {"id": "vectors", "type": "embeddings", "publisher": "nomic-ai"},
    ]})));
    let env = env(
        &server,
        &json!({"local_models": {"lm_studio_port": port(&lm)}}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.detect_agents().await;

    assert_eq!(
        models(
            &env.runtime.model_catalog(thread).await.unwrap(),
            "lm-studio"
        )
        .unwrap(),
        [(
            "lm-studio/vision".to_owned(),
            "vision".to_owned(),
            Some(32_768)
        )]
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
    assert!(
        ollama_server
            .fixed_requests()
            .iter()
            .all(|request| !request.path.starts_with("/api/"))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opening_the_selector_probes_again_and_a_server_comes_and_goes() {
    let server = TestServer::start().await;
    let ollama_server = TestServer::start().await;
    ollama(&ollama_server, &["llama3.2:latest"]);
    let env = env(
        &server,
        &json!({"local_models": {"ollama_port": port(&ollama_server), "lm_studio_port": closed_port()}}),
    )
    .await;
    let thread = thread(&env, &server).await;

    env.runtime.reprobe_local_servers(thread).await;
    assert!(models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama").is_some());

    ollama_server.always("GET", "/api/tags", Reply::text(503, "stopping"));
    env.runtime.reprobe_local_servers(thread).await;
    assert_eq!(
        models(&env.runtime.model_catalog(thread).await.unwrap(), "ollama"),
        None
    );

    ollama(&ollama_server, &["qwen3:8b"]);
    env.runtime.reprobe_local_servers(thread).await;
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(
        models(&catalog, "ollama")
            .map(|models| models.into_iter().map(|model| model.0).collect::<Vec<_>>()),
        Some(vec!["ollama/qwen3:8b".to_owned()])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_last_catalog_stays_while_the_selector_probes_again() {
    let server = TestServer::start().await;
    let lm = TestServer::start().await;
    lm_studio(&lm);
    let env = env(
        &server,
        &json!({"local_models": {
            "ollama_port": closed_port(),
            "lm_studio_port": port(&lm),
            "probe_timeout_ms": 60_000,
        }}),
    )
    .await;
    let thread = thread(&env, &server).await;
    env.runtime.reprobe_local_servers(thread).await;
    assert!(
        models(
            &env.runtime.model_catalog(thread).await.unwrap(),
            "lm-studio"
        )
        .is_some()
    );
    silent_lm_studio(&lm);
    let asked = lm.fixed_requests().len();

    let runtime = env.runtime.clone();
    let probe = tokio::spawn(async move { runtime.reprobe_local_servers(thread).await });
    wait_until("the probe asks LM Studio again", async || {
        (lm.fixed_requests().len() > asked).then_some(())
    })
    .await;

    let catalog = tokio::time::timeout(PATIENCE, env.runtime.model_catalog(thread))
        .await
        .expect("the catalog does not wait for the probe")
        .unwrap();
    assert!(!probe.is_finished(), "the probe is still waiting");
    assert!(
        models(&catalog, "lm-studio").is_some(),
        "the last catalog stays"
    );
    probe.abort();
}
