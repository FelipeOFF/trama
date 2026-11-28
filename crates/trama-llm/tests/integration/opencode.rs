//! O `OpenCode` Zen e o Go (F17): a chave do CLI, o catálogo que diz a API de cada modelo e o
//! request pelo adapter dessa API.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use common::anthropic::{failed, message_end, message_start, text, text_block};
use common::chat::{content, done, finish, role, usage_chunk};
use common::gemini::{last, usage_metadata};
use common::openai::{completed, created, message_item, message_json, usage_json};
use common::opencode::{
    CATALOG_PATH, GO_KEY, USAGE_PATH, ZEN_KEY, ask, catalog, catalog_model, go, listing, on_server,
    usage_ok, zen,
};
use common::{Ending, MemoryKey, Recorded, Reply, TestServer, collect, message};
use serde_json::{Value, json};
use trama_core::{FailureCategory, Role, StopReason, ThreadId};
use trama_llm::credentials::Credentials;
use trama_llm::opencode::{self, OpenCode, Plan};
use trama_llm::{
    Api, CancellationToken, Effort, Model, Outcome, Provider, Request, StreamEnd, StreamEvent,
    ThinkingMode,
};

#[tokio::test]
async fn a_zen_model_on_chat_completions_answers_with_the_key_as_bearer() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["qwen3-coder"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder") }),
    ));
    server.reply(Reply::sse(
        role() + &content("Oi") + &finish("stop") + &usage_chunk(3, 0, 1) + &done(),
    ));

    let events = collect(ask(&zen(&server), "qwen3-coder", "Olá")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(end.content, [text("Oi")]);
    let requests = server.requests();
    let paths: Vec<&str> = requests
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert_eq!(
        paths,
        [
            "/zen/go/v1/usage",
            "/v1/models",
            "/api.json",
            "/v1/chat/completions"
        ]
    );
    let bearer = format!("Bearer {ZEN_KEY}");
    assert_eq!(requests[3].header("authorization"), Some(bearer.as_str()));
    assert_eq!(requests[3].json()["model"], "qwen3-coder");
}

/// Um modelo do catálogo com o pacote próprio do AI SDK.
fn with_package(mut model: Value, npm: &str) -> Value {
    model["provider"] = json!({ "npm": npm });
    model
}

#[tokio::test]
async fn the_catalog_tells_the_api_of_each_listed_model() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&[
        "claude-opus-4-7",
        "gpt-5.5",
        "qwen3-coder",
        "gemini-3-pro",
        "mistral-large",
    ]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({
            "claude-opus-4-7": with_package(
                catalog_model("claude-opus-4-7", "Claude Opus 4.7"), "@ai-sdk/anthropic"
            ),
            "gpt-5.5": with_package(catalog_model("gpt-5.5", "GPT-5.5"), "@ai-sdk/openai"),
            "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder"),
            "gemini-3-pro": with_package(
                catalog_model("gemini-3-pro", "Gemini 3 Pro"), "@ai-sdk/google"
            ),
            // Um pacote de outra API não tem adapter no Trama.
            "mistral-large": with_package(
                catalog_model("mistral-large", "Mistral Large"), "@ai-sdk/mistral"
            ),
        }),
    ));

    let models = zen(&server).models().await.unwrap();

    let model = |id: &str, name: &str, api: Api| Model {
        display_name: name.to_owned(),
        context_window: Some(200_000),
        max_output_tokens: Some(32_000),
        api: Some(api),
        // The catalog lists only text as their input.
        images: false,
        ..Model::new(id)
    };
    assert_eq!(
        models,
        [
            model("claude-opus-4-7", "Claude Opus 4.7", Api::Messages),
            model("gpt-5.5", "GPT-5.5", Api::Responses),
            model("qwen3-coder", "Qwen3 Coder", Api::ChatCompletions),
            model("gemini-3-pro", "Gemini 3 Pro", Api::Gemini),
        ]
    );
    let requests = server.requests();
    let bearer = format!("Bearer {ZEN_KEY}");
    assert_eq!(requests[1].header("authorization"), Some(bearer.as_str()));
    // O catálogo de metadados é público: a chave não vai para outro endereço.
    assert_eq!(requests[2].header("authorization"), None);
}

/// Os ids dos modelos que `provider` lista com estes ids na listagem e estes modelos no
/// catálogo, sob o provider `key` (`opencode` ou `opencode-go`).
async fn listed_ids(
    provider: OpenCode,
    server: &TestServer,
    key: &str,
    ids: &[&str],
    models: Value,
) -> Vec<String> {
    server.reply(usage_ok());
    server.reply(listing(ids));
    server.reply(catalog(key, "@ai-sdk/openai-compatible", models));
    let models = provider.models().await.unwrap();
    models.into_iter().map(|model| model.id).collect()
}

#[tokio::test]
async fn the_catalog_leaves_out_what_the_trama_cannot_use() {
    let server = TestServer::start().await;
    let mut old = catalog_model("old", "Old");
    old["status"] = json!("deprecated");
    let mut free = catalog_model("free", "Free");
    free["cost"] = json!({ "input": 0, "output": 0 });
    let mut no_tools = catalog_model("no-tools", "No tools");
    no_tools["tool_call"] = json!(false);
    let mut image_only = catalog_model("image-only", "Image only");
    image_only["modalities"]["output"] = json!(["image"]);
    let mut no_context = catalog_model("no-context", "No context");
    no_context["limit"] = json!({ "output": 4096 });
    let mut beta = catalog_model("beta", "Beta");
    beta["status"] = json!("beta");

    let ids = listed_ids(
        zen(&server),
        &server,
        "opencode",
        &[
            "beta",
            "missing",
            "old",
            "free",
            "no-tools",
            "image-only",
            "no-context",
            "broken",
            "renamed",
            "usable",
        ],
        json!({
            "usable": catalog_model("usable", "Usable"),
            "beta": beta,
            "old": old,
            "free": free,
            "no-tools": no_tools,
            "image-only": image_only,
            "no-context": no_context,
            "broken": { "id": 3 },
            "renamed": catalog_model("other-id", "Renamed"),
            "unlisted": catalog_model("unlisted", "Unlisted"),
        }),
    )
    .await;

    // Na ordem da listagem; o que não está nela não entra, mesmo no catálogo.
    assert_eq!(ids, ["beta", "usable"]);
}

#[tokio::test]
async fn a_free_model_stays_on_go() {
    let server = TestServer::start().await;
    let mut free = catalog_model("free", "Free");
    free["cost"] = json!({ "input": 0, "output": 0 });

    let ids = listed_ids(
        go(&server),
        &server,
        "opencode-go",
        &["free"],
        json!({ "free": free }),
    )
    .await;

    assert_eq!(ids, ["free"]);
}

#[tokio::test]
async fn a_thinking_model_announces_the_efforts_of_the_catalog() {
    let server = TestServer::start().await;
    let mut efforts = catalog_model("efforts", "Efforts");
    efforts["reasoning"] = json!(true);
    efforts["reasoning_options"] = json!([
        { "type": "budget", "values": ["max"] },
        { "type": "effort", "values": [" High", "low", "medium", "none", "turbo", "low"] },
    ]);
    let mut plain = catalog_model("plain", "Plain");
    plain["reasoning"] = json!(true);
    let mut silent = catalog_model("silent", "Silent");
    silent["reasoning_options"] = json!([{ "type": "effort", "values": ["low"] }]);
    server.reply(usage_ok());
    server.reply(listing(&["efforts", "plain", "silent"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "efforts": efforts, "plain": plain, "silent": silent }),
    ));

    let models = zen(&server).models().await.unwrap();

    let thinking: Vec<(&str, ThinkingMode, &[Effort])> = models
        .iter()
        .map(|model| (model.id.as_str(), model.thinking, model.efforts.as_slice()))
        .collect();
    assert_eq!(
        thinking,
        [
            (
                "efforts",
                ThinkingMode::Adaptive,
                &[Effort::Low, Effort::Medium, Effort::High][..]
            ),
            ("plain", ThinkingMode::Adaptive, &[][..]),
            ("silent", ThinkingMode::None, &[][..]),
        ]
    );
}

#[tokio::test]
async fn a_listing_without_any_usable_model_is_a_failure() {
    let server = TestServer::start().await;
    let mut no_tools = catalog_model("no-tools", "No tools");
    no_tools["tool_call"] = json!(false);
    server.reply(usage_ok());
    server.reply(listing(&["no-tools", "missing"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "no-tools": no_tools }),
    ));

    let failure = zen(&server).models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Internal);
    assert_eq!(
        failure.message,
        "o catálogo do OpenCode Zen não tem nenhum modelo que o Trama consiga usar"
    );
}

#[tokio::test]
async fn a_listing_with_only_obsolete_models_is_empty() {
    let server = TestServer::start().await;
    let mut old = catalog_model("old", "Old");
    old["status"] = json!("deprecated");

    let ids = listed_ids(
        zen(&server),
        &server,
        "opencode",
        &["old"],
        json!({ "old": old }),
    )
    .await;

    assert!(ids.is_empty());
}

/// Manda ao Zen um request ao modelo do pacote `npm`, que responde com `answer`, e devolve o fim
/// do stream e o request que chegou ao modelo.
async fn answered_by(npm: &str, model: &str, answer: Reply) -> (StreamEnd, Recorded) {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&[model]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ model: with_package(catalog_model(model, model), npm) }),
    ));
    server.reply(answer);
    let events = collect(ask(&zen(&server), model, "Olá")).await;
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    let request = server.requests().pop().expect("o request não chegou");
    (end.clone(), request)
}

fn completed_with(end: &StreamEnd, answer: &str) {
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{end:?}"
    );
    assert_eq!(end.content, [text(answer)]);
}

#[tokio::test]
async fn a_model_on_the_messages_api_goes_by_the_anthropic_adapter_with_the_bearer_key() {
    let answer = Reply::sse(
        message_start("msg_1", 3) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
    );

    let (end, request) = answered_by("@ai-sdk/anthropic", "claude-opus-4-7", answer).await;

    completed_with(&end, "Oi");
    assert_eq!(request.path, "/v1/messages");
    let bearer = format!("Bearer {ZEN_KEY}");
    assert_eq!(request.header("authorization"), Some(bearer.as_str()));
    // A referência manda a chave em `x-api-key` na Messages.
    assert_eq!(request.header("x-api-key"), Some(ZEN_KEY));
    assert_eq!(request.header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(request.json()["model"], "claude-opus-4-7");
}

#[tokio::test]
async fn a_model_on_the_responses_api_goes_by_the_openai_adapter_over_sse() {
    let answer = Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Oi"])
            + &completed(
                "resp_1",
                json!([message_json("msg_1", "Oi")]),
                usage_json(3, 0, 1),
            ),
    );

    let (end, request) = answered_by("@ai-sdk/openai", "gpt-5.5", answer).await;

    completed_with(&end, "Oi");
    assert_eq!(request.path, "/v1/responses");
    let bearer = format!("Bearer {ZEN_KEY}");
    assert_eq!(request.header("authorization"), Some(bearer.as_str()));
    assert_eq!(request.json()["model"], "gpt-5.5");
}

#[tokio::test]
async fn a_model_on_the_gemini_api_goes_by_the_gemini_adapter_on_v1() {
    let answer = Reply::sse(last(
        "resp_1",
        json!([{ "text": "Oi" }]),
        "STOP",
        usage_metadata(3, 1),
    ));

    let (end, request) = answered_by("@ai-sdk/google", "gemini-3-pro", answer).await;

    completed_with(&end, "Oi");
    assert_eq!(
        request.path,
        "/v1/models/gemini-3-pro:streamGenerateContent?alt=sse"
    );
    let bearer = format!("Bearer {ZEN_KEY}");
    assert_eq!(request.header("authorization"), Some(bearer.as_str()));
    // A referência manda a chave também no header do Gemini.
    assert_eq!(request.header("x-goog-api-key"), Some(ZEN_KEY));
}

/// A recusa do endpoint de uso, como o `OpenCode` responde.
fn refused(status: u16) -> Reply {
    Reply::json(status, json!({ "error": "Unauthorized" }))
}

#[tokio::test]
async fn a_refused_go_key_leaves_the_provider_unavailable_with_the_reason() {
    let server = TestServer::start().await;
    server.reply(refused(401));
    let provider = go(&server);

    let failure = provider.models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.status, Some(401));
    assert_eq!(
        failure.message,
        "o OpenCode recusou a chave de API do OpenCode Go"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1, "só a chave foi conferida: {requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, USAGE_PATH);
    let bearer = format!("Bearer {GO_KEY}");
    assert_eq!(requests[0].header("authorization"), Some(bearer.as_str()));
}

#[tokio::test]
async fn a_go_key_without_the_subscription_leaves_the_provider_unavailable() {
    let server = TestServer::start().await;
    server.reply(refused(403));

    let events = collect(ask(&go(&server), "kimi-k3", "Olá")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::PermissionDenied);
    assert_eq!(failure.status, Some(403));
    assert_eq!(
        failure.message,
        "a conta do OpenCode não tem a assinatura Go"
    );
    assert_eq!(end.content, []);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn a_zen_key_without_the_go_subscription_is_accepted() {
    let server = TestServer::start().await;
    server.reply(refused(403));
    server.reply(listing(&["qwen3-coder"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder") }),
    ));

    let models = zen(&server).models().await.unwrap();

    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["qwen3-coder"]);
}

fn paths(server: &TestServer) -> Vec<String> {
    server
        .requests()
        .into_iter()
        .map(|request| request.path)
        .collect()
}

fn short_chat_answer() -> Reply {
    Reply::sse(role() + &content("Oi") + &finish("stop") + &done())
}

#[tokio::test]
async fn an_accepted_key_is_not_checked_again() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["qwen3-coder"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder") }),
    ));
    server.reply(short_chat_answer());
    server.reply(short_chat_answer());
    let provider = zen(&server);

    provider.models().await.unwrap();
    collect(ask(&provider, "qwen3-coder", "Olá")).await;
    collect(ask(&provider.clone(), "qwen3-coder", "De novo")).await;

    assert_eq!(
        paths(&server),
        [
            USAGE_PATH,
            "/v1/models",
            "/api.json",
            "/v1/chat/completions",
            "/v1/chat/completions"
        ]
    );
}

#[tokio::test]
async fn a_refused_key_stays_refused_without_asking_again() {
    let server = TestServer::start().await;
    server.reply(refused(401));
    let provider = go(&server);

    provider.models().await.unwrap_err();
    let events = collect(ask(&provider, "kimi-k3", "Olá")).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(paths(&server), [USAGE_PATH]);
}

#[tokio::test]
async fn a_check_that_fails_on_the_way_is_asked_again() {
    let server = TestServer::start().await;
    server.reply(Reply::text(500, "internal error"));
    server.reply(usage_ok());
    let provider = go(&server);

    let failure = provider.check_key().await.unwrap_err();
    provider.check_key().await.unwrap();

    assert_eq!(failure.category, FailureCategory::ServerError);
    assert_eq!(paths(&server), [USAGE_PATH, USAGE_PATH]);
}

#[tokio::test]
async fn a_model_out_of_the_catalog_fails_without_a_request_to_it() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["qwen3-coder"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder") }),
    ));

    let events = collect(ask(&zen(&server), "gpt-9", "Olá")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::NotFound);
    assert_eq!(
        failure.message,
        "o modelo `gpt-9` não está no catálogo do OpenCode Zen"
    );
    assert_eq!(end.content, []);
    assert_eq!(paths(&server), [USAGE_PATH, "/v1/models", "/api.json"]);
}

#[tokio::test]
async fn the_thread_goes_in_the_opencode_session_header() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["qwen3-coder"]));
    server.reply(catalog(
        "opencode",
        "@ai-sdk/openai-compatible",
        json!({ "qwen3-coder": catalog_model("qwen3-coder", "Qwen3 Coder") }),
    ));
    server.reply(short_chat_answer());
    server.reply(short_chat_answer());
    let provider = zen(&server);
    let thread = ThreadId::new();
    let mut in_thread = Request::new("qwen3-coder", vec![message(Role::User, "Olá")], 64);
    in_thread.thread = Some(thread);

    collect(provider.stream(in_thread, CancellationToken::new())).await;
    collect(ask(&provider, "qwen3-coder", "Sem thread")).await;

    let requests = server.requests();
    assert_eq!(
        requests[3].header("x-opencode-session"),
        Some(thread.to_string().as_str())
    );
    assert_eq!(requests[4].header("x-opencode-session"), None);
}

#[tokio::test]
async fn cancelling_while_the_catalog_loads_ends_the_stream_cancelled() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["qwen3-coder"]).ending(Ending::Hang));
    let cancel = CancellationToken::new();
    let request = Request::new("qwen3-coder", vec![message(Role::User, "Olá")], 64);
    let stream = zen(&server).stream(request, cancel.clone());

    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel();
    let events = collect(stream).await;

    assert_eq!(
        events,
        [StreamEvent::End(StreamEnd {
            outcome: Outcome::Cancelled,
            content: vec![],
            usage: None,
            attempts: vec![],
        })]
    );
}

#[test]
fn the_default_addresses_are_the_ones_of_the_reference() {
    assert_eq!(opencode::ZEN_BASE_URL, "https://opencode.ai/zen");
    assert_eq!(opencode::GO_BASE_URL, "https://opencode.ai/zen/go");
    assert_eq!(opencode::USAGE_URL, "https://opencode.ai/zen/go/v1/usage");
    assert_eq!(opencode::CATALOG_URL, "https://models.opencode.ai/api.json");
}

/// Grava o `auth.json` do CLI do `OpenCode` com a chave de `id`.
fn write_cli_auth(file: &Path, id: &str, key: &str) {
    let auth = json!({ id: { "type": "api", "key": key } });
    std::fs::write(file, auth.to_string()).unwrap();
}

/// As credenciais numa pasta vazia, só com o `auth.json` do CLI.
fn cli_credentials(dir: &Path, auth_file: &Path) -> Arc<Credentials> {
    Arc::new(
        Credentials::new(dir, MemoryKey::empty())
            .with_opencode_auth_files([auth_file.to_path_buf()]),
    )
}

#[tokio::test]
async fn the_key_the_cli_saved_is_used_without_pasting_it_again() {
    let server = TestServer::start().await;
    server.reply(usage_ok());
    server.reply(listing(&["kimi-k3"]));
    server.reply(catalog(
        "opencode-go",
        "@ai-sdk/openai-compatible",
        json!({ "kimi-k3": catalog_model("kimi-k3", "Kimi K3") }),
    ));
    server.reply(short_chat_answer());
    let dir = tempfile::tempdir().unwrap();
    let auth_file = dir.path().join("auth.json");
    write_cli_auth(&auth_file, "opencode-go", "sk-go-do-cli");
    let credentials = cli_credentials(dir.path(), &auth_file);
    let provider = on_server(OpenCode::from_credentials(Plan::Go, credentials), &server);

    let events = collect(ask(&provider, "kimi-k3", "Olá")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    completed_with(end, "Oi");
    let requests = server.requests();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        let expected = (request.path != CATALOG_PATH).then_some("Bearer sk-go-do-cli");
        assert_eq!(
            request.header("authorization"),
            expected,
            "{}",
            request.path
        );
    }
}

#[tokio::test]
async fn a_new_key_is_checked_again_after_a_refusal() {
    let server = TestServer::start().await;
    server.reply(refused(401));
    server.reply(usage_ok());
    let dir = tempfile::tempdir().unwrap();
    let auth_file = dir.path().join("auth.json");
    write_cli_auth(&auth_file, "opencode", "sk-zen-velha");
    let credentials = cli_credentials(dir.path(), &auth_file);
    let provider = on_server(OpenCode::from_credentials(Plan::Zen, credentials), &server);

    provider.check_key().await.unwrap_err();
    write_cli_auth(&auth_file, "opencode", "sk-zen-nova");
    provider.check_key().await.unwrap();

    let keys: Vec<Option<String>> = server
        .requests()
        .iter()
        .map(|request| request.header("authorization").map(str::to_owned))
        .collect();
    assert_eq!(
        keys,
        [
            Some("Bearer sk-zen-velha".to_owned()),
            Some("Bearer sk-zen-nova".to_owned())
        ]
    );
}
