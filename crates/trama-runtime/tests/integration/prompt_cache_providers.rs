//! O cache do prompt na Responses e no `OpenRouter` pela API do runtime (J14, J34): a
//! `prompt_cache_key` da thread e do modelo na `OpenAI`, no `ChatGPT`, no `OpenCode` GPT e no Grok
//! ligado, o `cache_control` em partes no `OpenRouter`, e nada no Copilot nem nos outros serviços
//! da Chat Completions.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::opencode;
use common::{Env, Heard, Recorded, Reply, TestServer, WsReply, chat, copilot, finish, openai};
use serde_json::{Value, json};
use trama_core::{
    CacheBaseline, CacheBaselineKind, CacheEvent, CacheEventKind, CacheTtl, CacheWriteSplit,
    ContentBlock, FailureCategory, StopReason, ThreadId, TurnState,
};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::{Prompt, TurnEvent, TurnOutcome};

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

/// Guarda um login por assinatura válido por uma hora.
fn signed_in(env: &Env, provider: &ProviderId, access: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires =
        trama_core::Timestamp::from_millis(i64::try_from(now.as_millis()).unwrap() + 3_600_000);
    let tokens = OAuthTokens::new("rt-guardado")
        .with_access(access, Some(expires))
        .with_account("conta-1");
    Credentials::new(env.runtime.instance().dir(), env.keys.clone())
        .set(provider, Credential::OAuth(tokens))
        .unwrap();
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

/// Roda mais um turno na thread, com o modelo.
async fn again(env: &Env, thread: ThreadId, model: &str) -> TurnOutcome {
    let prompt = Prompt::text("De novo").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .prompt_thread(thread, prompt)
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await.1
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

/// Uma resposta curta da Responses API.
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

/// Os corpos dos requests à Responses que o servidor recebeu, na ordem.
fn responses(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/responses"))
        .map(Recorded::json)
        .collect()
}

/// A `OpenAI` no servidor local, por SSE, com o TTL do provider quando há um, e o catálogo do
/// `ChatGPT` num servidor à parte, que vale enquanto o ambiente existir.
async fn openai_env(server: &TestServer, ttl: Option<&str>) -> (Env, TestServer) {
    let catalog = TestServer::start().await;
    catalog.always("GET", "/models", openai::catalog(vec![]));
    let mut settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "catalog_url": catalog.base_url(),
    } } });
    if let Some(ttl) = ttl {
        settings["providers"]["openai"]["prompt_cache"] = json!({ "ttl": ttl });
    }
    let variables = [
        ("OPENAI_API_KEY", "chave-openai"),
        ("TRAMA_DISABLE_OPENAI_WEBSOCKET", "1"),
    ];
    let env = env_with(server, &variables, &settings).await;
    server.always(
        "GET",
        "/models",
        openai::listing(&["gpt-5.5", "gpt-5.5-mini"]),
    );
    (env, catalog)
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_without_a_setting_sends_the_key_of_the_thread_and_the_model_in_every_round() {
    let server = TestServer::start().await;
    let (env, _catalog) = openai_env(&server, None).await;
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::function_call_item(0, "call_1", "list_directory", &["{}"])
            + &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2)),
    ));
    server.reply(responses_answer("Pronto."));

    let (thread, outcome) = turn(&env, "openai/gpt-5.5").await;

    assert_completed(&outcome);
    let sent = responses(&server);
    assert_eq!(sent.len(), 2);
    let expected = format!("{thread}/gpt-5.5");
    assert_eq!(sent[0]["prompt_cache_key"], expected.as_str());
    assert_eq!(sent[1]["prompt_cache_key"], expected.as_str());
    let records = env.other_connection().request_usage(thread).unwrap();
    assert_eq!(records[0].requested_ttl, Some(CacheTtl::OneHour));
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_sends_the_same_key_in_the_response_create_of_the_websocket() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "websocket_url": server.ws_url("/responses"),
        "catalog_url": server.base_url(),
    } } });
    let env = env_with(&server, &[("OPENAI_API_KEY", "chave-openai")], &settings).await;
    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.websocket(WsReply::events(
        &(openai::created("resp_1")
            + &openai::completed("resp_1", json!([]), openai::usage_json(3, 0, 2))),
    ));

    let (thread, outcome) = turn(&env, "openai/gpt-5.5").await;

    assert_completed(&outcome);
    let heard = server.heard();
    let Some((_, Heard::Message(create))) = heard.first() else {
        panic!("o WebSocket não recebeu o request: {heard:?}");
    };
    assert_eq!(create["type"], "response.create");
    assert_eq!(
        create["prompt_cache_key"],
        format!("{thread}/gpt-5.5").as_str()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn on_the_responses_five_minutes_and_one_hour_send_the_same_key_and_off_none() {
    let mut keys = Vec::new();
    for ttl in ["5m", "1h", "off"] {
        let server = TestServer::start().await;
        let (env, _catalog) = openai_env(&server, Some(ttl)).await;
        server.reply(responses_answer("Oi"));

        let (thread, _) = turn(&env, "openai/gpt-5.5").await;

        let body = responses(&server).pop().unwrap();
        keys.push(body.get("prompt_cache_key").map(|key| {
            key.as_str()
                .unwrap()
                .replace(&thread.to_string(), "<thread>")
        }));
    }

    let expected = Some("<thread>/gpt-5.5".to_owned());
    assert_eq!(keys, [expected.clone(), expected, None]);
}

#[tokio::test(flavor = "multi_thread")]
async fn coming_back_to_a_model_in_the_thread_sends_its_key_again() {
    let server = TestServer::start().await;
    let (env, _catalog) = openai_env(&server, None).await;
    for _ in 0..3 {
        server.reply(responses_answer("Oi"));
    }

    let (thread, _) = turn(&env, "openai/gpt-5.5").await;
    assert_completed(&again(&env, thread, "openai/gpt-5.5-mini").await);
    assert_completed(&again(&env, thread, "openai/gpt-5.5").await);

    let keys: Vec<Value> = responses(&server)
        .into_iter()
        .map(|body| body["prompt_cache_key"].clone())
        .collect();
    assert_eq!(keys.len(), 3);
    assert_eq!(keys[2], keys[0]);
    assert_ne!(keys[1], keys[0]);
    assert_eq!(keys[1], format!("{thread}/gpt-5.5-mini").as_str());
}

#[tokio::test(flavor = "multi_thread")]
async fn chatgpt_sends_the_key_on_the_codex_backend() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "chatgpt": { "base_url": server.base_url() } } });
    let env = env_with(
        &server,
        &[("TRAMA_DISABLE_OPENAI_WEBSOCKET", "1")],
        &settings,
    )
    .await;
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    server.reply(openai::catalog(vec![openai::catalog_model(
        "gpt-6-luna",
        &["low", "medium"],
        Some("low"),
        400_000,
    )]));
    server.reply(responses_answer("Oi"));

    let (thread, outcome) = turn(&env, "chatgpt/gpt-6-luna").await;

    assert_completed(&outcome);
    let body = responses(&server).pop().unwrap();
    assert_eq!(
        body["prompt_cache_key"],
        format!("{thread}/gpt-6-luna").as_str()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_sends_the_key_to_a_gpt_model() {
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let settings = json!({ "providers": { "opencode-go": {
        "base_url": server.base_url(),
        "usage_url": format!("{}{}", server.base_url(), opencode::USAGE_PATH),
        "catalog_url": format!("{}{}", server.base_url(), opencode::CATALOG_PATH),
    } } });
    let env = env_with(&anthropic, &[("OPENCODE_GO_API_KEY", "sk-go")], &settings).await;
    server.reply(opencode::usage_ok());
    server.reply(opencode::listing(&["gpt-6-sol"]));
    server.reply(opencode::catalog(
        "opencode-go",
        "@ai-sdk/openai",
        json!({ "gpt-6-sol": opencode::catalog_model("gpt-6-sol", "GPT") }),
    ));
    server.reply(responses_answer("Oi"));

    let (thread, outcome) = turn(&env, "opencode-go/gpt-6-sol").await;

    assert_completed(&outcome);
    let body = responses(&server).pop().unwrap();
    assert_eq!(
        body["prompt_cache_key"],
        format!("{thread}/gpt-6-sol").as_str()
    );
}

/// Roda um turno no Grok com estas settings além do endereço e devolve o corpo do request.
async fn grok_turn(extra: &Value) -> (ThreadId, Value) {
    let server = TestServer::start().await;
    let mut settings = json!({ "providers": { "grok": { "base_url": server.base_url() } } });
    if let Some(cache) = extra.pointer("/providers/grok/prompt_cache") {
        settings["providers"]["grok"]["prompt_cache"] = cache.clone();
    }
    if let Some(models) = extra.get("models") {
        settings["models"] = models.clone();
    }
    let env = env_with(&server, &[], &settings).await;
    signed_in(&env, &ProviderId::Grok, "at-grok");
    server.reply(Reply::json(
        200,
        json!({ "data": [{
            "model": "grok-4.6", "apiBackend": "responses", "contextWindow": 256_000,
        }] }),
    ));
    server.reply(responses_answer("Oi"));

    let (thread, outcome) = turn(&env, "grok/grok-4.6").await;

    assert_completed(&outcome);
    (thread, responses(&server).pop().unwrap())
}

#[tokio::test(flavor = "multi_thread")]
async fn grok_goes_without_a_key_until_the_provider_or_the_model_turns_it_on() {
    let (_, body) = grok_turn(&json!({})).await;
    assert_eq!(body.get("prompt_cache_key"), None, "{body}");

    for on in [
        json!({ "providers": { "grok": { "prompt_cache": { "ttl": "1h" } } } }),
        json!({ "models": { "grok/grok-4.6": { "prompt_cache": { "ttl": "5m" } } } }),
    ] {
        let (thread, body) = grok_turn(&on).await;
        assert_eq!(
            body["prompt_cache_key"],
            format!("{thread}/grok-4.6").as_str(),
            "{on}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn copilot_on_the_responses_goes_without_a_key_even_with_the_ttl_on() {
    let server = TestServer::start().await;
    let settings = json!({
        "providers": { "copilot": {
            "github_url": server.base_url(),
            "github_api_url": server.base_url(),
            "prompt_cache": { "ttl": "1h" },
        } },
        "models": { "copilot/gpt-6-codex": { "prompt_cache": { "ttl": "1h" } } },
    });
    let env = env_with(&server, &[("GH_COPILOT_TOKEN", "token-copilot")], &settings).await;
    server.reply(copilot::endpoint(&server.base_url()));
    server.reply(copilot::models(vec![copilot::listed(
        "gpt-6-codex",
        &["/responses"],
    )]));
    server.reply(responses_answer("Oi"));

    let (_, outcome) = turn(&env, "copilot/gpt-6-codex").await;

    assert_completed(&outcome);
    let body = responses(&server).pop().unwrap();
    assert_eq!(body.get("prompt_cache_key"), None, "{body}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_key_ends_the_round_with_the_error_of_the_provider_without_a_retry() {
    let server = TestServer::start().await;
    let (env, _catalog) = openai_env(&server, None).await;
    server.reply(openai::api_error(
        400,
        Some("invalid_request_error"),
        None,
        "prompt_cache_key: not supported",
    ));
    server.reply(responses_answer("Oi"));

    let (_, outcome) = turn(&env, "openai/gpt-5.5").await;

    let TurnState::Failed { category, .. } = &outcome.turn.state else {
        panic!("o turno não falhou: {outcome:?}");
    };
    assert_eq!(*category, FailureCategory::InvalidRequest);
    let sent = responses(&server);
    assert_eq!(sent.len(), 1);
    assert!(sent[0]["prompt_cache_key"].is_string());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_title_and_the_hook_prompt_go_without_a_key_on_openai() {
    let server = TestServer::start().await;
    let settings = json!({
        "providers": { "openai": {
            "base_url": server.base_url(),
            "catalog_url": server.base_url(),
        } },
        "hooks": { "Stop": [{
            "matcher": "",
            "hooks": [{ "type": "prompt", "prompt": "Pode parar?" }],
        }] },
    });
    let variables = [
        ("OPENAI_API_KEY", "chave-openai"),
        ("TRAMA_DISABLE_OPENAI_WEBSOCKET", "1"),
    ];
    let env = env_with(&server, &variables, &settings).await;
    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.reply(responses_answer("Oi"));
    server.reply(responses_answer(&json!({ "ok": true }).to_string()));

    let (_, outcome) = turn(&env, "openai/gpt-5.5").await;
    env.runtime.wait_titles().await;

    assert_completed(&outcome);
    let sent = responses(&server);
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert!(sent[0]["prompt_cache_key"].is_string());
    assert_eq!(sent[1]["instructions"], trama_hooks::PROMPT_SYSTEM);
    assert_eq!(sent[1].get("prompt_cache_key"), None);
    let titles = server.side_requests();
    assert_eq!(titles.len(), 1, "o título vai ao modelo da thread");
    assert_eq!(titles[0].json().get("prompt_cache_key"), None);
}

/// Uma resposta curta da Chat Completions, com o uso informado.
fn chat_answer(text: &str, usage: &Value) -> Reply {
    Reply::sse(
        chat::role()
            + &chat::content(text)
            + &chat::finish("stop")
            + &chat::data(json!({
                "id": "chatcmpl-1", "object": "chat.completion.chunk",
                "created": 1_700_000_000, "model": "m", "choices": [], "usage": usage,
            }))
            + &chat::done(),
    )
}

fn small_usage() -> Value {
    json!({ "prompt_tokens": 3, "completion_tokens": 1, "total_tokens": 4 })
}

/// Os corpos dos requests à Chat Completions que o servidor recebeu, na ordem.
fn chats(server: &TestServer) -> Vec<Value> {
    server
        .requests()
        .iter()
        .filter(|request| request.method == "POST" && request.path.ends_with("/chat/completions"))
        .map(Recorded::json)
        .collect()
}

/// O `OpenRouter` no servidor local, com estas settings a mais no provider e a listagem de
/// `model`.
async fn openrouter_env(server: &TestServer, extra: &Value, model: Value) -> Env {
    let mut settings = json!({ "providers": { "openrouter": { "base_url": server.base_url() } } });
    if let Value::Object(fields) = extra {
        for (name, value) in fields {
            settings["providers"]["openrouter"][name] = value.clone();
        }
    }
    let env = env_with(
        server,
        &[("OPENROUTER_API_KEY", "chave-openrouter")],
        &settings,
    )
    .await;
    server.always(
        "GET",
        "/models",
        Reply::json(200, json!({ "data": [model] })),
    );
    env
}

/// O texto numa parte com o marcador do TTL.
/// O texto da última mensagem do request, a do bloco `<checkout-path>` do primeiro turno (K40),
/// onde fica o marcador do cache.
fn last_text(body: &Value) -> String {
    let last = body["messages"].as_array().unwrap().last().unwrap();
    let text = last["content"][0]["text"]
        .as_str()
        .or_else(|| last["content"].as_str())
        .unwrap();
    assert!(text.starts_with(common::CHECKOUT_PATH), "{body}");
    text.to_owned()
}

fn marked(text: &str, ttl: Option<&str>) -> Value {
    let marker = match ttl {
        Some(ttl) => json!({ "type": "ephemeral", "ttl": ttl }),
        None => json!({ "type": "ephemeral" }),
    };
    json!([{ "type": "text", "text": text, "cache_control": marker }])
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_without_a_setting_marks_for_one_hour_and_records_the_write_of_one_hour() {
    let server = TestServer::start().await;
    let env = openrouter_env(
        &server,
        &json!({}),
        json!({ "id": "anthropic/claude-opus-5.5" }),
    )
    .await;
    server.reply(chat_answer(
        "Oi",
        &json!({
            "prompt_tokens": 140, "completion_tokens": 2, "total_tokens": 142,
            "prompt_tokens_details": { "cached_tokens": 0, "cache_write_tokens": 120 },
        }),
    ));

    let (thread, outcome) = turn(&env, "openrouter/anthropic/claude-opus-5.5").await;

    assert_completed(&outcome);
    let body = chats(&server).pop().unwrap();
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    let system = messages[0]["content"]
        .as_array()
        .expect("o system não veio em partes");
    assert_eq!(
        system[0]["cache_control"],
        json!({ "type": "ephemeral", "ttl": "1h" })
    );
    assert_eq!(
        messages.last().unwrap()["content"],
        marked(&last_text(&body), Some("1h"))
    );
    assert_eq!(body.to_string().matches("cache_control").count(), 2);
    let written = CacheWriteSplit {
        five_minutes: 0,
        one_hour: 120,
    };
    assert_eq!(outcome.turn.usage.unwrap().cache_write_split, Some(written));
    let records = env.other_connection().request_usage(thread).unwrap();
    assert_eq!(records[0].requested_ttl, Some(CacheTtl::OneHour));
    assert_eq!(records[0].usage.cache_write_split, Some(written));
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_marks_five_minutes_without_the_ttl_and_off_sends_the_body_of_today() {
    for (ttl, expected) in [("5m", Some(None)), ("off", None)] {
        let server = TestServer::start().await;
        let extra = json!({ "prompt_cache": { "ttl": ttl } });
        let env = openrouter_env(&server, &extra, json!({ "id": "qwen/qwen-9" })).await;
        server.reply(chat_answer("Oi", &small_usage()));

        turn(&env, "openrouter/qwen/qwen-9").await;

        let body = chats(&server).pop().unwrap();
        let last = &body["messages"].as_array().unwrap().last().unwrap()["content"];
        if let Some(expected) = expected {
            assert_eq!(*last, marked(&last_text(&body), expected), "{ttl}");
        } else {
            assert_eq!(*last, last_text(&body).as_str());
            assert!(body["messages"][0]["content"].is_string());
            assert!(!body.to_string().contains("cache_control"), "{body}");
        }
    }
}

/// O corpo do request de conversa de um turno no modelo, com estas settings e as respostas que
/// vêm antes da do turno.
async fn chat_turn(
    settings: impl Fn(&TestServer) -> Value,
    variables: &[(&str, &str)],
    before: impl Fn(&TestServer) -> Vec<Reply>,
    model: &str,
) -> Value {
    let server = TestServer::start().await;
    let env = env_with(&server, variables, &settings(&server)).await;
    for reply in before(&server) {
        server.reply(reply);
    }
    server.reply(chat_answer("Oi", &small_usage()));

    let (_, outcome) = turn(&env, model).await;

    assert_completed(&outcome);
    chats(&server)
        .pop()
        .expect("o provider não recebeu o request")
}

#[tokio::test(flavor = "multi_thread")]
async fn the_custom_and_copilot_on_the_chat_completions_send_the_body_of_today_with_the_ttl_on() {
    let on = json!({ "ttl": "1h" });
    let custom = chat_turn(
        |server| {
            json!({ "providers": { "local": {
                "api": "chat_completions", "base_url": server.base_url(), "prompt_cache": on,
            } } })
        },
        &[],
        |_| vec![Reply::json(200, json!({ "data": [{ "id": "qwen" }] }))],
        "local/qwen",
    )
    .await;
    let copilot = chat_turn(
        |server| {
            json!({ "providers": { "copilot": {
                "github_url": server.base_url(),
                "github_api_url": server.base_url(),
                "prompt_cache": on,
            } } })
        },
        &[("GH_COPILOT_TOKEN", "token-copilot")],
        |server| {
            vec![
                copilot::endpoint(&server.base_url()),
                copilot::models(vec![copilot::listed("gpt-6-mini", &["/chat/completions"])]),
            ]
        },
        "copilot/gpt-6-mini",
    )
    .await;

    for body in [custom, copilot] {
        assert!(!body.to_string().contains("cache_control"), "{body}");
        let prompt = common::messages(&body);
        assert_eq!(prompt.last().unwrap()["content"], "Oi");
        let last = &body["messages"].as_array().unwrap().last().unwrap()["content"];
        assert_eq!(*last, last_text(&body).as_str());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn on_openrouter_the_title_the_hook_and_the_summary_go_without_a_marker() {
    let server = TestServer::start().await;
    let extra = json!({});
    let env = openrouter_env(
        &server,
        &extra,
        json!({
            "id": "small", "context_length": 32_768,
            "top_provider": { "max_completion_tokens": 16_384 }
        }),
    )
    .await;
    let hooks = json!({ "Stop": [{
        "matcher": "",
        "hooks": [{ "type": "prompt", "prompt": "Pode parar?" }],
    }] });
    let file = env.runtime.instance().settings();
    let mut settings: Value = serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    settings["hooks"] = hooks;
    fs::write(&file, settings.to_string()).unwrap();
    let ok = json!({ "ok": true }).to_string();
    server.reply(chat_answer(&"palavra ".repeat(100_000), &small_usage()));
    server.reply(chat_answer(&ok, &small_usage()));
    server.reply(chat_answer("<summary>Resumo.</summary>", &small_usage()));
    server.reply(chat_answer("Continuando.", &small_usage()));
    server.reply(chat_answer(&ok, &small_usage()));

    let (thread, outcome) = turn(&env, "openrouter/small").await;
    assert_completed(&outcome);
    env.runtime.wait_titles().await;
    assert_completed(&again(&env, thread, "openrouter/small").await);

    let sent = chats(&server);
    assert_eq!(sent.len(), 5, "{sent:?}");
    let marked_count = |body: &Value| body.to_string().matches("cache_control").count();
    assert_eq!(marked_count(&sent[0]), 2, "a conversa");
    assert_eq!(
        sent[1]["messages"][0]["content"],
        trama_hooks::PROMPT_SYSTEM
    );
    assert_eq!(marked_count(&sent[1]), 0, "o hook");
    assert!(sent[2].get("tools").is_none(), "o terceiro é o resumo");
    assert_eq!(marked_count(&sent[2]), 0, "o resumo");
    assert_eq!(marked_count(&sent[3]), 2, "a conversa depois do resumo");
    let titles = server.side_requests();
    assert!(!titles.is_empty(), "a thread não pediu o título");
    for title in titles {
        assert_eq!(marked_count(&title.json()), 0, "o título");
    }
}

/// Roda mais um turno na thread, com o modelo, e devolve as quebras de cache que ele avisou.
async fn warned_again(env: &Env, thread: ThreadId, model: &str) -> Vec<CacheEvent> {
    let prompt = Prompt::text("De novo").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .prompt_thread(thread, prompt)
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle)
        .await
        .0
        .into_iter()
        .filter_map(|event| match event {
            TurnEvent::CacheBreak(event) => Some(event),
            _ => None,
        })
        .collect()
}

/// Os eventos de cache do transcript da thread.
fn cache_events(env: &Env, thread: ThreadId) -> Vec<CacheEvent> {
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| common::conversation(&record.messages))
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Cache(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

fn responses_usage(input: u64, cached: u64) -> Reply {
    Reply::sse(
        openai::created("resp_1")
            + &openai::message_item(0, "msg_1", &["Oi"])
            + &openai::completed(
                "resp_1",
                json!([openai::message_json("msg_1", "Oi")]),
                openai::usage_json(input, cached, 2),
            ),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_break_on_the_responses_stays_in_the_transcript_without_a_warning() {
    let server = TestServer::start().await;
    let (env, _catalog) = openai_env(&server, None).await;
    server.reply(responses_usage(100, 300));
    server.reply(responses_usage(420, 0));
    let (thread, _) = turn(&env, "openai/gpt-5.5").await;

    let warned = warned_again(&env, thread, "openai/gpt-5.5").await;

    assert_eq!(warned, []);
    let events = cache_events(&env, thread);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].kind, CacheEventKind::Break);
    assert_eq!(
        events[0].baseline.map(|baseline| baseline.kind),
        Some(CacheBaselineKind::ObservedCacheActivity)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_responses_predecessor_that_only_reported_input_is_an_inferred_baseline() {
    let server = TestServer::start().await;
    let (env, _catalog) = openai_env(&server, None).await;
    server.reply(responses_usage(400, 0));
    server.reply(responses_usage(420, 0));
    let (thread, _) = turn(&env, "openai/gpt-5.5").await;

    let warned = warned_again(&env, thread, "openai/gpt-5.5").await;

    assert_eq!(warned, []);
    let events = cache_events(&env, thread);
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].baseline,
        Some(CacheBaseline {
            kind: CacheBaselineKind::InferredFromPromptTokens,
            input_tokens: 400,
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_break_on_the_openrouter_marker_warns() {
    let server = TestServer::start().await;
    let env = openrouter_env(
        &server,
        &json!({}),
        json!({ "id": "anthropic/claude-opus-5.5" }),
    )
    .await;
    for cache_write in [120, 130] {
        server.reply(chat_answer(
            "Oi",
            &json!({
                "prompt_tokens": 140, "completion_tokens": 2, "total_tokens": 142,
                "prompt_tokens_details": { "cached_tokens": 0, "cache_write_tokens": cache_write },
            }),
        ));
    }
    let model = "openrouter/anthropic/claude-opus-5.5";
    let (thread, _) = turn(&env, model).await;

    let warned = warned_again(&env, thread, model).await;

    assert_eq!(warned, cache_events(&env, thread));
    assert_eq!(warned.len(), 1);
    assert_eq!(warned[0].cache_write, 130);
}
