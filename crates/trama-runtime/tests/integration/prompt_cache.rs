//! O cache do prompt na família Messages pela API do runtime (J13, J34, J35): o TTL de
//! `providers.<id>.prompt_cache.ttl` e de `models.<id>.prompt_cache.ttl`, com o padrão de cada
//! provider, decide o marcador do corpo que o provider recebe.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;

use common::anthropic::{
    api_error, cache_usage, listed, listed_thinking, listing, message_end, message_start,
    message_start_with, text_block,
};
use common::{Env, Reply, TestServer, copilot, finish, openai, opencode, tool_use_block};
use serde_json::{Value, json};
use trama_core::{CacheTtl, CacheWriteSplit, FailureCategory, StopReason, ThreadId, TurnState};
use trama_runtime::{Prompt, RuntimeError, SettingsError, TurnOutcome};

fn write(file: &Path, settings: &Value) {
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, settings.to_string()).unwrap();
}

#[tokio::test]
async fn the_ttl_takes_five_minutes_one_hour_or_off_in_the_provider_and_in_the_model() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = opened.opened.workspace.id;
    let file = env.project().join(".trama").join("settings.json");

    for ttl in ["5m", "1h", "off"] {
        write(
            &file,
            &json!({
                "providers": { "anthropic": { "prompt_cache": { "ttl": ttl } } },
                "models": { "anthropic/claude-opus-5-5": { "prompt_cache": { "ttl": ttl } } },
            }),
        );
        env.runtime.settings(workspace).await.unwrap();
    }
    for (settings, key) in [
        (
            json!({ "providers": { "anthropic": { "prompt_cache": { "ttl": "1d" } } } }),
            "providers.anthropic.prompt_cache.ttl",
        ),
        (
            json!({ "models": { "anthropic/claude-opus-5-5": { "prompt_cache": { "ttl": 60 } } } }),
            "models.anthropic/claude-opus-5-5.prompt_cache.ttl",
        ),
    ] {
        write(&file, &settings);

        let error = match env.runtime.settings(workspace).await {
            Err(RuntimeError::Settings(error)) => error,
            other => panic!("as settings foram aceitas: {other:?}"),
        };

        let SettingsError::Invalid {
            key: found,
            message,
            ..
        } = &error
        else {
            panic!("não é um valor inválido: {error:?}");
        };
        assert_eq!(found, key);
        assert!(message.contains("`5m` ou `1h` ou `off`"), "{message}");
    }
}

/// Um ambiente com a Anthropic do servidor, estas variáveis a mais e estas settings na instância.
async fn env_with(server: &TestServer, variables: &[(&str, &str)], settings: &Value) -> Env {
    let mut variables: Vec<(String, String)> = variables
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    variables.push(("ANTHROPIC_API_KEY".to_owned(), common::KEY.to_owned()));
    variables.push(("ANTHROPIC_BASE_URL".to_owned(), server.base_url()));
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

/// Roda um turno numa thread nova com o modelo e devolve a thread e o desfecho.
async fn turn(env: &Env, model: &str) -> (ThreadId, TurnOutcome) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;
    (thread, outcome)
}

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Os corpos dos requests de conversa da Messages API que o servidor recebeu, na ordem.
fn conversations(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/v1/messages"))
        .map(common::Recorded::json)
        .collect()
}

/// O marcador do TTL pedido.
fn marker(ttl: &str) -> Value {
    match ttl {
        "5m" => json!({ "type": "ephemeral" }),
        _ => json!({ "type": "ephemeral", "ttl": ttl }),
    }
}

/// O corpo leva o marcador de topo: no topo, no system em blocos e só na última tool.
fn assert_top(body: &Value, ttl: &str) {
    let marker = marker(ttl);
    assert_eq!(body["cache_control"], marker, "{body}");
    let system = body["system"]
        .as_array()
        .expect("o system não veio em blocos");
    assert_eq!(system.len(), 1);
    assert_eq!(system[0]["cache_control"], marker);
    let tools = body["tools"].as_array().unwrap();
    assert_eq!(tools.last().unwrap()["cache_control"], marker);
    let marked = tools
        .iter()
        .filter(|tool| tool.get("cache_control").is_some())
        .count();
    assert_eq!(marked, 1);
    assert!(!body["messages"].to_string().contains("cache_control"));
}

/// O corpo sai sem nenhum marcador e com o system, se tem um, em texto, como sem cache.
fn assert_unmarked(body: &Value) {
    assert!(!body.to_string().contains("cache_control"), "{body}");
    assert!(!body["system"].is_array(), "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn anthropic_without_a_setting_marks_the_top_the_system_and_the_last_tool_for_one_hour() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start_with("msg_1", cache_usage(100, 0, 50, None))
            + &text_block(0, &["Oi"])
            + &message_end("end_turn", 7),
    ));
    let env = Env::new(&server).await;

    let (thread, outcome) = turn(&env, "anthropic/claude-opus-5-5").await;

    assert_top(&conversations(&server)[0], "1h");
    // Sem o detalhe do TTL na resposta, a gravação conta no TTL pedido.
    let written = CacheWriteSplit {
        five_minutes: 0,
        one_hour: 50,
    };
    assert_eq!(outcome.turn.usage.unwrap().cache_write_split, Some(written));
    let records = env.other_connection().request_usage(thread).unwrap();
    assert_eq!(records[0].requested_ttl, Some(CacheTtl::OneHour));
    assert_eq!(records[0].usage.cache_write_split, Some(written));
    let daily = env.other_connection().daily_usage().unwrap();
    assert_eq!(daily[0].usage.cache_write_split, Some(written));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ttl_of_the_provider_gives_the_marker_and_off_leaves_the_body_as_without_cache() {
    for (ttl, expected) in [("5m", Some("5m")), ("1h", Some("1h")), ("off", None)] {
        let server = TestServer::start().await;
        server.reply(answer("Oi"));
        let settings = json!({ "providers": { "anthropic": { "prompt_cache": { "ttl": ttl } } } });
        let env = env_with(&server, &[], &settings).await;

        let (thread, _) = turn(&env, "anthropic/claude-opus-5-5").await;

        let body = &conversations(&server)[0];
        match expected {
            Some(expected) => assert_top(body, expected),
            None => assert_unmarked(body),
        }
        let records = env.other_connection().request_usage(thread).unwrap();
        let requested = expected.map(|ttl| ttl.parse::<CacheTtl>().unwrap());
        assert_eq!(records[0].requested_ttl, requested, "{ttl}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_ttl_of_the_model_wins_over_the_provider_by_the_id_without_the_effort() {
    for (provider, model, expected) in [
        ("off", "1h", Some("1h")),
        ("1h", "off", None),
        ("1h", "5m", Some("5m")),
    ] {
        let server = TestServer::start().await;
        server.reply(answer("Oi"));
        let settings = json!({
            "providers": { "anthropic": { "prompt_cache": { "ttl": provider } } },
            "models": { "anthropic/claude-opus-5-5": { "prompt_cache": { "ttl": model } } },
        });
        let env = env_with(&server, &[], &settings).await;
        server.always(
            "GET",
            "/v1/models",
            listing(vec![listed_thinking(
                "claude-opus-5-5",
                32_000,
                &["low", "high"],
            )]),
        );

        turn(&env, "anthropic/claude-opus-5-5[effort=high]").await;

        let body = &conversations(&server)[0];
        assert_eq!(body["output_config"]["effort"], "high");
        match expected {
            Some(expected) => assert_top(body, expected),
            None => assert_unmarked(body),
        }
    }
}

/// As settings do `OpenCode` Go no servidor de teste.
fn opencode_settings(server: &TestServer) -> Value {
    json!({ "providers": { "opencode-go": {
        "base_url": server.base_url(),
        "usage_url": format!("{}{}", server.base_url(), opencode::USAGE_PATH),
        "catalog_url": format!("{}{}", server.base_url(), opencode::CATALOG_PATH),
    } } })
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_gives_a_claude_model_the_body_of_anthropic_for_one_hour_but_not_its_auxiliaries()
{
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let mut settings = opencode_settings(&server);
    settings["hooks"] = json!({ "Stop": [{
        "matcher": "",
        "hooks": [{ "type": "prompt", "prompt": "Pode parar?" }],
    }] });
    let env = env_with(&anthropic, &[("OPENCODE_GO_API_KEY", "sk-go")], &settings).await;
    server.reply(opencode::usage_ok());
    server.reply(opencode::listing(&["claude-opus-4-7"]));
    server.reply(opencode::catalog(
        "opencode-go",
        "@ai-sdk/anthropic",
        json!({ "claude-opus-4-7": opencode::catalog_model("claude-opus-4-7", "Claude") }),
    ));
    server.reply(answer("Oi"));
    server.reply(answer(&json!({ "ok": true }).to_string()));

    let (_, outcome) = turn(&env, "opencode-go/claude-opus-4-7").await;
    env.runtime.wait_titles().await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let sent = conversations(&server);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_top(&sent[0], "1h");
    assert_eq!(sent[1]["system"], trama_hooks::PROMPT_SYSTEM);
    assert_unmarked(&sent[1]);
    let titles = server.side_requests();
    assert_eq!(titles.len(), 1, "o título vai ao modelo da thread");
    assert_unmarked(&titles[0].json());
}

/// Roda um turno no modelo Claude do Copilot na Messages, com estas settings além das do Copilot,
/// e devolve o corpo do request de conversa.
async fn copilot_turn(settings: Value) -> Value {
    let server = TestServer::start().await;
    let mut all = json!({ "providers": { "copilot": {
        "github_url": server.base_url(),
        "github_api_url": server.base_url(),
    } } });
    if let Some(ttl) = settings.pointer("/providers/copilot/prompt_cache") {
        all["providers"]["copilot"]["prompt_cache"] = ttl.clone();
    }
    if let Some(models) = settings.get("models") {
        all["models"] = models.clone();
    }
    let env = env_with(&server, &[("GH_COPILOT_TOKEN", "token-copilot")], &all).await;
    server.reply(copilot::endpoint(&server.base_url()));
    server.reply(copilot::models(vec![copilot::listed(
        "claude-opus-5.5",
        &["/v1/messages"],
    )]));
    server.reply(answer("Oi"));

    turn(&env, "copilot/claude-opus-5.5").await;

    conversations(&server)
        .pop()
        .expect("o Copilot não recebeu o request")
}

#[tokio::test(flavor = "multi_thread")]
async fn copilot_on_the_messages_goes_without_a_marker_until_the_provider_or_the_model_turns_it_on()
{
    assert_unmarked(&copilot_turn(json!({})).await);
    // O modelo do vendor não vale no Copilot: o cache é de cada provider.
    assert_unmarked(
        &copilot_turn(json!({ "models": {
            "anthropic/claude-opus-5.5": { "prompt_cache": { "ttl": "1h" } }
        } }))
        .await,
    );
    assert_top(
        &copilot_turn(json!({ "providers": { "copilot": { "prompt_cache": { "ttl": "1h" } } } }))
            .await,
        "1h",
    );
    assert_top(
        &copilot_turn(json!({ "models": {
            "copilot/claude-opus-5.5": { "prompt_cache": { "ttl": "5m" } }
        } }))
        .await,
        "5m",
    );
}

/// Roda um turno num provider custom na Messages com o TTL do modelo e devolve o corpo.
async fn custom_turn(ttl: Option<&str>) -> Value {
    let server = TestServer::start().await;
    let mut settings = json!({ "providers": { "gateway": {
        "api": "messages",
        "base_url": server.base_url(),
    } } });
    if let Some(ttl) = ttl {
        settings["models"] =
            json!({ "gateway/claude-opus-5-5": { "prompt_cache": { "ttl": ttl } } });
    }
    let env = env_with(&server, &[], &settings).await;
    server.reply(answer("Oi"));

    turn(&env, "gateway/claude-opus-5-5").await;

    conversations(&server)
        .pop()
        .expect("o custom não recebeu o request")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_messages_provider_marks_the_last_block_for_five_minutes_and_the_top_for_one_hour()
{
    assert_unmarked(&custom_turn(None).await);

    let explicit = custom_turn(Some("5m")).await;
    let last = explicit["messages"].as_array().unwrap().last().unwrap()["content"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(explicit.to_string().matches("cache_control").count(), 1);
    assert!(explicit["system"].is_string());

    assert_top(&custom_turn(Some("1h")).await, "1h");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_other_apis_take_the_key_without_changing_what_they_send() {
    let server = TestServer::start().await;
    let on = json!({ "ttl": "1h" });
    let settings = json!({ "providers": {
        "openai": { "base_url": server.base_url(), "catalog_url": server.base_url(), "prompt_cache": on },
        "openrouter": { "base_url": server.base_url(), "prompt_cache": on },
        "google": { "base_url": server.base_url(), "prompt_cache": on },
        "local": { "api": "chat_completions", "base_url": server.base_url(), "prompt_cache": on },
    } });
    let variables = [
        ("OPENAI_API_KEY", "k"),
        ("OPENROUTER_API_KEY", "k"),
        ("GEMINI_API_KEY", "k"),
        ("TRAMA_DISABLE_OPENAI_WEBSOCKET", "1"),
    ];
    let env = env_with(&server, &variables, &settings).await;
    let refused = || Reply::json(400, json!({ "error": { "message": "não" } }));

    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.reply(refused());
    turn(&env, "openai/gpt-5.5").await;
    server.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "anthropic/claude-opus-5.5" }] }),
    ));
    server.reply(refused());
    turn(&env, "openrouter/anthropic/claude-opus-5.5").await;
    server.reply(Reply::json(
        200,
        json!({ "models": [{
            "name": "models/gemini-3.1-pro-preview", "displayName": "Gemini 3.1 Pro",
            "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536,
            "supportedGenerationMethods": ["generateContent"]
        }] }),
    ));
    server.reply(refused());
    turn(&env, "google/gemini-3.1-pro-preview").await;
    server.reply(Reply::json(200, json!({ "data": [{ "id": "qwen" }] })));
    server.reply(refused());
    turn(&env, "local/qwen").await;

    let sent: Vec<_> = server
        .requests()
        .into_iter()
        .filter(|request| request.method == "POST")
        .collect();
    assert_eq!(
        sent.len(),
        4,
        "{:?}",
        sent.iter().map(|r| &r.path).collect::<Vec<_>>()
    );
    for request in sent {
        assert!(
            !request.json().to_string().contains("cache_control"),
            "{}",
            request.path
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_marker_ends_the_round_with_the_error_of_the_provider_without_a_retry() {
    let server = TestServer::start().await;
    server.reply(api_error(
        400,
        "invalid_request_error",
        "cache_control.ttl: not supported",
    ));
    server.reply(answer("Oi"));
    let env = Env::new(&server).await;

    let (_, outcome) = turn(&env, "anthropic/claude-opus-5-5").await;

    let TurnState::Failed { category, .. } = &outcome.turn.state else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(*category, FailureCategory::InvalidRequest);
    let sent = conversations(&server);
    assert_eq!(sent.len(), 1);
    assert_top(&sent[0], "1h");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_change_of_the_ttl_between_two_rounds_of_the_turn_changes_the_next_request() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let set = json!({
        "op": "set", "path": "/providers/anthropic/prompt_cache/ttl", "value": "5m",
        "scope": "instance",
    });
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "trama_settings", &set)
            + &message_end("tool_use", 9),
    ));
    server.reply(answer("Pronto."));

    let (_, outcome) = finish(env.start("Encurte o cache").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let sent = conversations(&server);
    assert_eq!(sent.len(), 2);
    assert_top(&sent[0], "1h");
    assert_top(&sent[1], "5m");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_and_the_hook_prompt_go_without_a_marker_with_the_cache_on() {
    let server = TestServer::start().await;
    let settings = json!({ "hooks": { "Stop": [{
        "matcher": "",
        "hooks": [{ "type": "prompt", "prompt": "Pode parar?" }],
    }] } });
    let env = env_with(&server, &[], &settings).await;
    server.reply(answer("Oi"));
    server.reply(answer(&json!({ "ok": true }).to_string()));

    let (_, outcome) = turn(&env, "anthropic/claude-opus-5-5").await;
    env.runtime.wait_titles().await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let sent = conversations(&server);
    let (hooks, turns): (Vec<_>, Vec<_>) = sent
        .iter()
        .partition(|body| body["system"] == trama_hooks::PROMPT_SYSTEM);
    assert_eq!(hooks.len(), 1, "{sent:?}");
    assert_unmarked(hooks[0]);
    assert_top(turns[0], "1h");
    let title = server.side_requests();
    assert_eq!(title.len(), 1);
    assert_unmarked(&title[0].json());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_of_the_compaction_goes_without_a_marker_between_marked_rounds() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut model = listed("claude-haiku-4-5", 32_000);
    model["max_input_tokens"] = json!(20_000);
    server.always("GET", "/v1/models", listing(vec![model]));
    server.reply(answer(&"palavra ".repeat(12_500)));
    server.reply(answer("<summary>\nResumo da conversa.\n</summary>"));
    server.reply(answer("Continuando."));
    let (thread, _) = turn(&env, "anthropic/claude-haiku-4-5").await;

    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Continue"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    let sent = conversations(&server);
    assert_eq!(sent.len(), 3);
    assert_top(&sent[0], "1h");
    assert!(sent[1].get("tools").is_none(), "o segundo é o resumo");
    assert_unmarked(&sent[1]);
    assert_top(&sent[2], "1h");
}
