//! A compactação da thread que aproveita o cache do prompt pela API do runtime (J35 e J42 do
//! grill do M5): nos providers sem compactação nativa, o resumo continua a conversa da rodada com
//! o mesmo prefixo e o mesmo marcador quando o cache está quente, e cai no transcript quando não
//! está; e a `compaction.avoid_long_context` compacta antes de um request passar do limiar de
//! contexto longo do preço do modelo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;

use common::{
    Env, Recorded, Reply, TestServer, anthropic, chat, copilot, fakes, finish, opencode, xprotect,
};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::{CacheTtl, CompactionMethod, Purpose, StopReason, ThreadId, TurnState};
use trama_runtime::environments::{EnvironmentName, HostKey};
use trama_runtime::{Prompt, TurnEvent, TurnOutcome};

/// O modelo do `OpenRouter` dos testes: 80 mil tokens de janela com 8 mil de saída, o que dá a
/// janela útil de 72 mil e o gatilho em 50 mil.
const MODEL: &str = "openrouter/small";

/// A instrução que o hook `PreCompact` dá ao resumo.
const INSTRUCTION: &str = "Guarde as decisões de arquitetura";

/// Uma resposta longa, de uns `bytes` bytes.
fn long_text(bytes: usize) -> String {
    "palavra ".repeat(bytes / 8)
}

/// O modelo `small` como o `/models` do `OpenRouter` o lista, com esta janela.
fn small(window: u64) -> Value {
    json!({
        "id": "small", "context_length": window,
        "top_provider": { "max_completion_tokens": 8_000 }
    })
}

/// Uma resposta da Chat Completions que termina pelo motivo, com o uso informado.
fn chat_reply(text: &str, reason: &str, usage: &Value) -> Reply {
    Reply::sse(
        chat::role()
            + &chat::content(text)
            + &chat::finish(reason)
            + &chat::data(json!({
                "id": "chatcmpl-1", "object": "chat.completion.chunk",
                "created": 1_700_000_000, "model": "small", "choices": [], "usage": usage,
            }))
            + &chat::done(),
    )
}

fn said(text: &str) -> Reply {
    chat_reply(text, "stop", &small_usage())
}

fn small_usage() -> Value {
    json!({ "prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4 })
}

/// O uso de um request que gravou cache: o anterior que deixa o cache quente.
fn warm_usage() -> Value {
    json!({
        "prompt_tokens": 503, "completion_tokens": 1, "total_tokens": 504,
        "prompt_tokens_details": { "cached_tokens": 0, "cache_write_tokens": 500 },
    })
}

/// Uma resposta cujo request gravou cache.
fn warm(text: &str) -> Reply {
    chat_reply(text, "stop", &warm_usage())
}

/// Um turno de provider num servidor local, com um hook `PreCompact` que instrui o resumo.
struct Scene {
    /// O servidor do provider.
    server: TestServer,
    /// O servidor da Anthropic do ambiente, quando o provider fica em outro.
    _anthropic: Option<TestServer>,
    env: Env,
    scratch: TempDir,
}

impl Scene {
    /// O provider no `server`, com só esta variável de ambiente e estas settings na instância,
    /// mais o hook `PreCompact`. Sem `anthropic`, a Anthropic do ambiente fica no mesmo servidor.
    async fn on(
        server: TestServer,
        anthropic: Option<TestServer>,
        variable: Option<(&'static str, &'static str)>,
        settings: &Value,
    ) -> Self {
        let env = Env::with(anthropic.as_ref().unwrap_or(&server), move |options| {
            let Some((variable, value)) = variable else {
                return options;
            };
            options.with_env(common::without_agent(move |name| {
                (name == variable).then(|| value.to_owned())
            }))
        })
        .await;
        let scene = Self {
            server,
            _anthropic: anthropic,
            env,
            scratch: tempfile::tempdir().unwrap(),
        };
        let mut settings = settings.clone();
        settings["hooks"] = scene.pre_compact();
        scene.write_settings(&settings);
        scene
    }

    /// O `OpenRouter` com o `small` nesta janela e estas settings a mais na instância.
    async fn openrouter(window: u64, extra: &Value) -> Self {
        let server = TestServer::start().await;
        server.always(
            "GET",
            "/models",
            Reply::json(200, json!({ "data": [small(window)] })),
        );
        let mut settings =
            json!({ "providers": { "openrouter": { "base_url": server.base_url() } } });
        merge(&mut settings, extra);
        let variable = Some(("OPENROUTER_API_KEY", "chave-openrouter"));
        Self::on(server, None, variable, &settings).await
    }

    /// Os corpos dos requests à Messages API, na ordem.
    fn messages(&self) -> Vec<Value> {
        self.posts("/messages")
    }

    /// Os corpos dos `POST` a um caminho que termina em `end`, na ordem.
    fn posts(&self, end: &str) -> Vec<Value> {
        self.server
            .requests()
            .iter()
            .filter(|request| request.method == "POST" && request.path.ends_with(end))
            .map(Recorded::json)
            .collect()
    }

    /// O hook `PreCompact` que responde com a [`INSTRUCTION`].
    fn pre_compact(&self) -> Value {
        let path: PathBuf = self.scratch.path().join("pre.sh");
        fs::write(
            &path,
            format!("#!/bin/bash\ncat > /dev/null\necho '{INSTRUCTION}'\n"),
        )
        .unwrap();
        json!({ "PreCompact": [{
            "matcher": "auto",
            "hooks": [{ "type": "command", "command": xprotect::bash(&path) }],
        }] })
    }

    fn write_settings(&self, settings: &Value) {
        let file = self.env.runtime.instance().settings();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(file, settings.to_string()).unwrap();
    }

    /// Abre a thread no modelo com o prompt e espera o turno terminar.
    async fn start(&self, text: &str, model: &str) -> (ThreadId, TurnOutcome) {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        let prompt = Prompt::text(text).with_model(model.parse().unwrap());
        let handle = self
            .env
            .runtime
            .start_thread(opened.opened.checkout.id, prompt)
            .await
            .unwrap();
        let thread = handle.thread();
        let (_, outcome) = finish(handle).await;
        assert_completed(&outcome);
        (thread, outcome)
    }

    /// Manda o prompt à thread, no modelo pedido, e espera o turno terminar.
    async fn prompt(
        &self,
        thread: ThreadId,
        text: &str,
        model: Option<&str>,
    ) -> (Vec<TurnEvent>, TurnOutcome) {
        let mut prompt = Prompt::text(text);
        if let Some(model) = model {
            prompt = prompt.with_model(model.parse().unwrap());
        }
        finish(
            self.env
                .runtime
                .prompt_thread(thread, prompt)
                .await
                .unwrap()
                .started()
                .unwrap(),
        )
        .await
    }

    /// Os corpos dos requests à Chat Completions, na ordem.
    fn chats(&self) -> Vec<Value> {
        self.posts("/chat/completions")
    }

    /// Roda a thread até a compactação: um primeiro turno com uma resposta de `bytes` bytes e um
    /// segundo, "Continue", em que o resumo responde `summary` e a conversa segue.
    async fn compact(&self, bytes: usize, summary: Reply) -> (ThreadId, Vec<TurnEvent>) {
        self.compact_in(
            MODEL,
            warm(&long_text(bytes)),
            summary,
            said("Continuando."),
        )
        .await
    }

    /// Como [`Scene::compact`], no modelo e com as três respostas dadas.
    async fn compact_in(
        &self,
        model: &str,
        first: Reply,
        summary: Reply,
        then: Reply,
    ) -> (ThreadId, Vec<TurnEvent>) {
        self.server.reply(first);
        self.server.reply(summary);
        self.server.reply(then);
        let (thread, _) = self.start("Decisão: use SQLite", model).await;
        let (events, outcome) = self.prompt(thread, "Continue", None).await;
        assert_completed(&outcome);
        (thread, events)
    }
}

/// Junta as chaves de `extra` em `settings`, objeto por objeto.
fn merge(settings: &mut Value, extra: &Value) {
    if let (Value::Object(into), Value::Object(from)) = (settings, extra) {
        for (key, value) in from {
            match into.get_mut(key) {
                Some(existing) if existing.is_object() && value.is_object() => {
                    merge(existing, value);
                }
                _ => {
                    into.insert(key.clone(), value.clone());
                }
            }
        }
    }
}

fn assert_completed(outcome: &TurnOutcome) {
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        },
        "{outcome:?}"
    );
}

/// Os métodos das compactações que os eventos do turno avisaram.
fn compactions(events: &[TurnEvent]) -> Vec<CompactionMethod> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Compacted { method } => Some(*method),
            _ => None,
        })
        .collect()
}

/// O texto de uma mensagem da Chat Completions, em texto ou em partes, sem os marcadores.
fn text(message: &Value) -> String {
    match &message["content"] {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part["text"].as_str())
            .collect(),
        other => panic!("conteúdo inesperado: {other}"),
    }
}

/// Confere que o pedido de resumo é o transcript numa mensagem só, sem tools e sem marcador, com
/// a instrução do hook no pedido.
fn assert_transcript(summary: &Value) {
    assert!(summary.get("tools").is_none(), "{summary}");
    let messages = summary["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{summary}");
    assert!(!summary.to_string().contains("cache_control"), "{summary}");
    let asked = text(&messages[0]);
    assert!(asked.contains("<transcript>"), "{asked}");
    assert!(
        asked.ends_with(&format!(
            "{}\n\nAdditional instructions:\n{INSTRUCTION}",
            trama_llm::COMPACTION_PROMPT
        )),
        "{asked}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_continues_the_conversation_of_the_round_with_the_summary_request() {
    let scene = Scene::openrouter(80_000, &json!({})).await;
    // O resumo cortado no limite falha, e o request da rodada sai como estava.
    let unfinished = chat_reply("<summary>Pela metade", "length", &small_usage());

    let (_, events) = scene.compact(220_000, unfinished).await;

    assert!(compactions(&events).is_empty());
    let sent = scene.chats();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let (summary, round) = (&sent[1], &sent[2]);
    assert_eq!(summary["tools"], round["tools"]);
    assert!(round["tools"].is_array());
    let asked = summary["messages"].as_array().unwrap();
    let kept = round["messages"].as_array().unwrap();
    assert_eq!(asked.len(), kept.len() + 1, "{summary}");
    assert_eq!(asked[0], kept[0], "o mesmo system, com o marcador");
    for (asked, kept) in asked[1..kept.len()].iter().zip(&kept[1..]) {
        assert_eq!(asked["role"], kept["role"]);
        assert_eq!(text(asked), text(kept));
    }
    let last = asked.last().unwrap();
    assert_eq!(last["role"], "user");
    assert_eq!(
        text(last),
        format!(
            "{}\n\nAdditional instructions:\n{INSTRUCTION}",
            trama_llm::COMPACTION_PROMPT
        )
    );
    let marker = json!({ "type": "ephemeral", "ttl": "1h" });
    assert_eq!(last["content"][0]["cache_control"], marker);
    assert_eq!(
        kept.last().unwrap()["content"][0]["cache_control"],
        marker,
        "o mesmo marcador da rodada"
    );
    assert_eq!(summary.to_string().matches("cache_control").count(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_that_continues_the_conversation_is_recorded_with_its_cache_reads() {
    let scene = Scene::openrouter(80_000, &json!({})).await;
    let read = json!({
        "prompt_tokens": 60_000, "completion_tokens": 40, "total_tokens": 60_040,
        "prompt_tokens_details": { "cached_tokens": 58_000, "cache_write_tokens": 0 },
    });
    let summary = chat_reply("<summary>Resumo.</summary>", "stop", &read);

    let (thread, events) = scene.compact(220_000, summary).await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert!(
        scene.chats()[1]["tools"].is_array(),
        "o resumo continuou a conversa"
    );
    let records = scene.env.other_connection().request_usage(thread).unwrap();
    let summary = records
        .iter()
        .find(|record| record.purpose == Purpose::CompactionSummary)
        .expect("o resumo não foi gravado");
    assert_eq!(summary.usage.cache_read, 58_000);
    assert_eq!(summary.usage.input, 2_000);
    assert_eq!(summary.requested_ttl, Some(CacheTtl::OneHour));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_transcript_setting_always_summarizes_the_transcript_even_with_a_warm_cache() {
    let extra = json!({ "compaction": { "summary_request": "transcript" } });
    let scene = Scene::openrouter(80_000, &extra).await;

    let (_, events) = scene
        .compact(220_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert_transcript(&scene.chats()[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_when_the_ttl_of_the_provider_is_off() {
    let extra = json!({ "providers": { "openrouter": { "prompt_cache": { "ttl": "off" } } } });
    let scene = Scene::openrouter(80_000, &extra).await;

    scene
        .compact(220_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_transcript(&scene.chats()[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_when_the_ttl_of_the_model_is_off() {
    let extra = json!({ "models": { MODEL: { "prompt_cache": { "ttl": "off" } } } });
    let scene = Scene::openrouter(80_000, &extra).await;

    scene
        .compact(220_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_transcript(&scene.chats()[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_when_the_previous_request_is_past_the_ttl() {
    let scene = Scene::openrouter(80_000, &json!({})).await;
    scene.server.reply(said(&long_text(220_000)));
    scene.server.reply(said("<summary>Resumo.</summary>"));
    scene.server.reply(said("Continuando."));
    let (thread, _) = scene.start("Decisão: use SQLite", MODEL).await;
    scene.env.clock.advance(61 * 60 * 1_000);

    let (events, _) = scene.prompt(thread, "Continue", None).await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert_transcript(&scene.chats()[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_without_a_previous_request_of_the_model() {
    let scene = Scene::openrouter(80_000, &json!({})).await;
    scene.server.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [small(80_000), { "id": "big", "context_length": 1_000_000 }] }),
        ),
    );
    scene.server.reply(said(&long_text(220_000)));
    scene.server.reply(said("<summary>Resumo.</summary>"));
    scene.server.reply(said("Continuando."));
    let (thread, _) = scene.start("Decisão: use SQLite", "openrouter/big").await;

    let (events, _) = scene.prompt(thread, "Continue", Some(MODEL)).await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let sent = scene.chats();
    assert_eq!(sent[1]["model"], "small");
    assert_transcript(&sent[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_when_the_previous_request_cached_nothing() {
    let scene = Scene::openrouter(80_000, &json!({})).await;

    // Com o marcador explícito do `OpenRouter`, um anterior que não leu nem gravou nada não deixou
    // cache.
    let (_, events) = scene
        .compact_in(
            MODEL,
            said(&long_text(220_000)),
            said("<summary>Resumo.</summary>"),
            said("Continuando."),
        )
        .await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert_transcript(&scene.chats()[1]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_falls_back_to_the_transcript_when_the_conversation_does_not_fit() {
    let scene = Scene::openrouter(80_000, &json!({})).await;

    let (_, events) = scene
        .compact(400_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    assert_transcript(&scene.chats()[1]);
}

/// Uma resposta de texto da Messages API, que termina pelo motivo.
/// Uma resposta da Messages API cujo request gravou cache: o anterior que deixa o cache quente.
fn warm_messages_reply(text: &str) -> Reply {
    Reply::sse(
        anthropic::message_start_with("msg_1", anthropic::cache_usage(10, 0, 500, None))
            + &anthropic::text_block(0, &[text])
            + &anthropic::message_end("end_turn", 1),
    )
}

fn messages_reply(text: &str, stop: &str) -> Reply {
    Reply::sse(
        anthropic::message_start("msg_1", 10)
            + &anthropic::text_block(0, &[text])
            + &anthropic::message_end(stop, 1),
    )
}

/// O pedido de resumo da mensagem final, com a instrução do hook.
fn summary_prompt() -> String {
    format!(
        "{}\n\nAdditional instructions:\n{INSTRUCTION}",
        trama_llm::COMPACTION_PROMPT
    )
}

/// Um bloco sem o marcador de cache.
fn unmarked(block: &Value) -> Value {
    let mut block = block.clone();
    if let Some(fields) = block.as_object_mut() {
        fields.remove("cache_control");
    }
    block
}

/// Roda a thread na Messages API até um resumo que para no limite: ele falha, e o request da
/// rodada sai como estava. Confere que o pedido de resumo é esse request com o pedido de resumo
/// numa mensagem final, com o marcador explícito nela quando `explicit` vem.
async fn assert_continues_on_messages(
    scene: &Scene,
    model: &str,
    bytes: usize,
    explicit: Option<Value>,
) {
    let (_, events) = scene
        .compact_in(
            model,
            warm_messages_reply(&long_text(bytes)),
            messages_reply("<summary>Pela metade", "max_tokens"),
            messages_reply("Continuando.", "end_turn"),
        )
        .await;

    assert!(compactions(&events).is_empty());
    let sent = scene.messages();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let (summary, round) = (&sent[1], &sent[2]);
    for field in [
        "model",
        "system",
        "tools",
        "cache_control",
        "thinking",
        "max_tokens",
    ] {
        assert_eq!(summary.get(field), round.get(field), "{field}");
    }
    assert!(round["tools"].is_array());
    let asked = summary["messages"].as_array().unwrap();
    let kept = round["messages"].as_array().unwrap();
    assert_eq!(asked.len(), kept.len() + 1, "{summary}");
    let end = kept.len() - 1;
    assert_eq!(asked[..end], kept[..end]);
    let (before, previous) = (
        asked[end]["content"].as_array().unwrap(),
        kept[end]["content"].as_array().unwrap(),
    );
    assert_eq!(asked[end]["role"], kept[end]["role"]);
    assert_eq!(before.len(), previous.len());
    for (before, previous) in before.iter().zip(previous) {
        assert_eq!(unmarked(before), unmarked(previous));
    }
    let last = asked.last().unwrap();
    assert_eq!(last["role"], "user");
    let block = last["content"].as_array().unwrap().last().unwrap();
    assert_eq!(block["text"], summary_prompt().as_str());
    assert_eq!(block.get("cache_control"), explicit.as_ref());
    if explicit.is_some() {
        assert_eq!(
            previous.last().unwrap().get("cache_control"),
            explicit.as_ref()
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_continues_the_conversation_of_a_claude_model() {
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let mut model = opencode::catalog_model("claude-opus-4-7", "Claude");
    model["limit"] = json!({ "context": 100_000, "output": 8_000 });
    server.always("GET", opencode::USAGE_PATH, opencode::usage_ok());
    for path in ["/models", "/v1/models"] {
        server.always("GET", path, opencode::listing(&["claude-opus-4-7"]));
    }
    server.always(
        "GET",
        opencode::CATALOG_PATH,
        opencode::catalog(
            "opencode-go",
            "@ai-sdk/anthropic",
            json!({ "claude-opus-4-7": model }),
        ),
    );
    let settings = json!({ "providers": { "opencode-go": {
        "base_url": server.base_url(),
        "usage_url": format!("{}{}", server.base_url(), opencode::USAGE_PATH),
        "catalog_url": format!("{}{}", server.base_url(), opencode::CATALOG_PATH),
    } } });
    let variable = Some(("OPENCODE_GO_API_KEY", "sk-go"));
    let scene = Scene::on(server, Some(anthropic), variable, &settings).await;

    assert_continues_on_messages(&scene, "opencode-go/claude-opus-4-7", 320_000, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn copilot_continues_the_conversation_on_the_messages_with_the_cache_on() {
    let server = TestServer::start().await;
    let mut model = copilot::listed("claude-opus-5.5", &["/v1/messages"]);
    model["capabilities"]["limits"] = json!({
        "max_context_window_tokens": 100_000, "max_output_tokens": 8_000,
    });
    server.always("POST", "/graphql", copilot::endpoint(&server.base_url()));
    server.always("GET", "/models", copilot::models(vec![model]));
    let settings = json!({ "providers": { "copilot": {
        "github_url": server.base_url(),
        "github_api_url": server.base_url(),
        "prompt_cache": { "ttl": "1h" },
    } } });
    let variable = Some(("GH_COPILOT_TOKEN", "token-copilot"));
    let scene = Scene::on(server, None, variable, &settings).await;

    assert_continues_on_messages(&scene, "copilot/claude-opus-5.5", 300_000, None).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_continues_the_conversation_with_its_explicit_marker() {
    let server = TestServer::start().await;
    let mut model = anthropic::listed("claude-opus-5-5", 8_000);
    model["max_input_tokens"] = json!(100_000);
    let settings = json!({
        "providers": { "gateway": { "api": "messages", "base_url": server.base_url() } },
        "models": { "gateway/claude-opus-5-5": { "prompt_cache": { "ttl": "5m" } } },
    });
    let scene = Scene::on(server, None, None, &settings).await;
    scene
        .server
        .always("GET", "/v1/models", anthropic::listing(vec![model]));

    let marker = json!({ "type": "ephemeral" });
    assert_continues_on_messages(&scene, "gateway/claude-opus-5-5", 320_000, Some(marker)).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_providers_with_native_compaction_keep_it_in_both_modes() {
    for mode in ["conversation", "transcript"] {
        let server = TestServer::start().await;
        let settings = json!({ "compaction": { "summary_request": mode } });
        let scene = Scene::on(server, None, None, &settings).await;
        scene.server.reply(Reply::sse(
            anthropic::message_start("msg_1", 12)
                + &anthropic::compaction_block(0, Some("Resumo nativo."))
                + &anthropic::text_block(1, &["Oi"])
                + &anthropic::message_end("end_turn", 3),
        ));

        let handle = scene.env.start("Oi").await;
        let (events, outcome) = finish(handle).await;

        assert_completed(&outcome);
        assert_eq!(
            compactions(&events),
            [CompactionMethod::Anthropic],
            "{mode}"
        );
        let sent = scene.messages();
        assert_eq!(sent.len(), 1, "{mode}: {sent:?}");
        assert_eq!(
            sent[0]["context_management"]["edits"][0]["trigger"]["value"], 750_000,
            "{mode}"
        );
    }
}

/// O preço de teste do `small`, com este limiar de contexto longo.
fn priced(threshold: Option<u64>, avoid: bool) -> Value {
    let mut pricing = json!({ "input": 1, "output": 2 });
    if let Some(threshold) = threshold {
        pricing["long_context_threshold"] = json!(threshold);
    }
    json!({
        "compaction": { "avoid_long_context": avoid },
        "models": { MODEL: { "pricing": pricing } },
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn avoiding_the_long_context_compacts_before_the_threshold_of_the_price() {
    let scene = Scene::openrouter(80_000, &priced(Some(30_000), true)).await;

    let (_, events) = scene
        .compact(140_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let sent = scene.chats();
    assert_eq!(sent.len(), 3, "{sent:?}");
    let next = text(sent[2]["messages"].as_array().unwrap().last().unwrap());
    assert!(next.contains("<summary>\nResumo.\n</summary>"), "{next}");
    assert!(!next.contains("palavra"), "a conversa saiu do request");
}

#[tokio::test(flavor = "multi_thread")]
async fn avoiding_the_long_context_keeps_the_summary_request_below_the_threshold() {
    let scene = Scene::openrouter(80_000, &priced(Some(30_000), true)).await;

    // O cache está quente, mas continuar a conversa passaria do limiar: o resumo vai pelo
    // transcript cortado abaixo dele.
    let (_, events) = scene
        .compact(140_000, said("<summary>Resumo.</summary>"))
        .await;

    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let summary = &scene.chats()[1];
    assert_transcript(summary);
    let estimated = summary.to_string().len().div_ceil(4);
    assert!(estimated <= 30_000, "{estimated} tokens");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_setting_or_the_threshold_only_the_window_triggers_the_compaction() {
    for extra in [priced(Some(30_000), false), priced(None, true)] {
        let scene = Scene::openrouter(80_000, &extra).await;
        scene.server.reply(said(&long_text(140_000)));
        scene.server.reply(said("Continuando."));
        let (thread, _) = scene.start("Decisão: use SQLite", MODEL).await;

        let (events, outcome) = scene.prompt(thread, "Continue", None).await;

        assert_completed(&outcome);
        assert!(compactions(&events).is_empty(), "{extra}");
        assert_eq!(scene.chats().len(), 2, "{extra}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn avoiding_the_long_context_lowers_the_native_trigger_to_the_builtin_threshold() {
    let mut triggers = Vec::new();
    for avoid in [true, false] {
        let server = TestServer::start().await;
        let settings = json!({ "compaction": { "avoid_long_context": avoid } });
        let scene = Scene::on(server, None, None, &settings).await;
        scene.server.always(
            "GET",
            "/v1/models",
            anthropic::listing(vec![anthropic::listed("claude-haiku-5-5", 32_000)]),
        );
        // Os preços embutidos valem a partir da data da verificação deles.
        scene.env.clock.advance(400 * 24 * 60 * 60 * 1_000);
        scene.server.reply(messages_reply("Oi", "end_turn"));

        scene.start("Oi", "anthropic/claude-haiku-5-5").await;

        triggers.push(
            scene.messages()[0]["context_management"]["edits"][0]["trigger"]["value"].clone(),
        );
    }

    assert_eq!(triggers, [json!(100_000), json!(750_000)]);
}

/// Na Anthropic, que compacta pela API, a `compaction.avoid_long_context` compacta pelo resumo
/// antes do request que passaria do limiar de contexto longo: esse request não sai, e o seguinte
/// fica abaixo do limiar (J42). Sem a setting, o request sai inteiro e a compactação fica com a
/// API.
#[tokio::test(flavor = "multi_thread")]
async fn avoiding_the_long_context_summarizes_before_the_request_on_native_compaction() {
    for avoid in [true, false] {
        let server = TestServer::start().await;
        let settings = json!({ "compaction": { "avoid_long_context": avoid } });
        let scene = Scene::on(server, None, None, &settings).await;
        scene.server.always(
            "GET",
            "/v1/models",
            anthropic::listing(vec![anthropic::listed("claude-haiku-5-5", 32_000)]),
        );
        // Os preços embutidos valem a partir da data da verificação deles.
        scene.env.clock.advance(400 * 24 * 60 * 60 * 1_000);
        scene
            .server
            .reply(messages_reply(&long_text(500_000), "end_turn"));
        scene
            .server
            .reply(messages_reply("<summary>Resumo.</summary>", "end_turn"));
        scene
            .server
            .reply(messages_reply("Continuando.", "end_turn"));
        let (thread, _) = scene
            .start("Decisão: use SQLite", "anthropic/claude-haiku-5-5")
            .await;

        let (events, outcome) = scene.prompt(thread, "Continue", None).await;

        assert_completed(&outcome);
        let sent = scene.messages();
        if avoid {
            assert_eq!(compactions(&events), [CompactionMethod::Summary]);
            assert_eq!(sent.len(), 3, "{sent:?}");
            let last = sent[2].to_string();
            assert!(!last.contains("palavra"), "a conversa saiu do request");
            let estimated = last.len().div_ceil(4);
            assert!(estimated <= 100_000, "{estimated} tokens");
        } else {
            assert!(compactions(&events).is_empty());
            assert_eq!(sent.len(), 2, "{sent:?}");
            assert!(sent[1].to_string().contains("palavra"));
        }
    }
}

/// O começo do bloco de ambientes do turno.
const BLOCK: &str = "<execution-environment";

/// Quantas vezes o bloco de ambientes aparece no corpo do request.
fn blocks(body: &Value) -> usize {
    body.to_string().matches(BLOCK).count()
}

/// Uma resposta da Chat Completions que diz o texto e pede a página de uma saída de tool que não
/// existe, recusada pela tool local sem tocar em ambiente remoto; termina pelo motivo.
fn long_call(text: &str, id: &str) -> Reply {
    Reply::sse(
        chat::role()
            + &chat::content(text)
            + &chat::call_start(0, id, "read_tool_output")
            + &chat::call_arguments(0, "{\"output\":\"out_a1b2c3d4e5f6\"}")
            + &chat::finish("tool_calls")
            + &chat::data(json!({
                "id": "chatcmpl-1", "object": "chat.completion.chunk",
                "created": 1_700_000_000, "model": "small", "choices": [], "usage": warm_usage(),
            }))
            + &chat::done(),
    )
}

/// O bloco de ambientes volta na primeira rodada depois de um resumo no modo `conversation` (J48):
/// o caminho é o mesmo do transcript, mas o pedido de resumo continua a conversa e sai de um
/// request clonado da rodada, então o bloco estava nele também.
#[tokio::test(flavor = "multi_thread")]
async fn the_block_comes_back_on_the_first_round_after_a_conversation_summary() {
    let server = TestServer::start().await;
    server.always(
        "GET",
        "/models",
        Reply::json(200, json!({ "data": [small(80_000)] })),
    );
    let dir = tempfile::tempdir().unwrap();
    let installed = fakes::Fakes::install(dir.path());
    let path = installed.path().into_string().unwrap();
    let env = Env::with(&server, move |options| {
        options
            .with_env(common::without_agent(move |name| {
                (name == "OPENROUTER_API_KEY").then(|| "chave-openrouter".to_owned())
            }))
            .with_env_vars([("PATH".to_owned(), path)])
            .with_remote_binaries(fakes::remote_binaries())
    })
    .await;
    let scene = Scene {
        server,
        _anthropic: None,
        env,
        scratch: tempfile::tempdir().unwrap(),
    };
    let mut settings = json!({
        "providers": { "openrouter": { "base_url": scene.server.base_url() } },
        "environments": { "vps": { "kind": "ssh", "destination": "ana@vps" } },
    });
    settings["hooks"] = scene.pre_compact();
    scene.write_settings(&settings);
    let remote = installed.remote_home().join("app");
    fs::create_dir_all(&remote).unwrap();
    let opened = scene
        .env
        .runtime
        .open_workspace(scene.env.project())
        .await
        .unwrap();
    let name: EnvironmentName = "vps".parse().unwrap();
    let key = HostKey::from_line(&format!("x {}", fakes::HOST_KEY)).unwrap();
    scene
        .env
        .runtime
        .accept_host_key(scene.env.project(), &name, &key)
        .await
        .unwrap();
    scene
        .env
        .runtime
        .set_environment_path(scene.env.project(), &name, &remote.display().to_string())
        .await
        .unwrap();

    scene.server.reply(long_call(&long_text(220_000), "call_0"));
    scene.server.reply(said("<summary>Resumo.</summary>"));
    scene.server.reply(long_call("De novo.", "call_1"));
    scene.server.reply(said("Pronto."));

    let prompt = Prompt::text("Decisão: use SQLite em @vps").with_model(MODEL.parse().unwrap());
    let handle = scene
        .env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_completed(&outcome);
    assert_eq!(compactions(&events), [CompactionMethod::Summary]);
    let sent = scene.chats();
    assert_eq!(sent.len(), 4, "{sent:?}");
    assert_eq!(blocks(&sent[0]), 1, "o bloco do turno: {}", sent[0]);
    assert!(sent[1]["tools"].is_array(), "o resumo continuou a conversa");
    assert_eq!(
        blocks(&sent[1]),
        1,
        "o resumo que continua a conversa leva o bloco da rodada: {}",
        sent[1]
    );
    let asked = sent[1]["messages"].as_array().unwrap();
    assert!(
        text(asked.last().unwrap()).ends_with(&format!(
            "{}\n\nAdditional instructions:\n{INSTRUCTION}",
            trama_llm::COMPACTION_PROMPT
        )),
        "{}",
        sent[1]
    );
    assert_eq!(
        blocks(&sent[2]),
        0,
        "o marcador do resumo tirou o bloco do contexto: {}",
        sent[2]
    );
    assert_eq!(
        blocks(&sent[3]),
        1,
        "o bloco volta na primeira rodada depois do resumo: {}",
        sent[3]
    );
}
