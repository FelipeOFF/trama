//! Os providers da M3a num turno pela API do runtime (H02): cada família de API contra o
//! servidor local roteirizado, com os endereços nas settings da instância e as credenciais que o
//! Trama já resolve.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::time::{SystemTime, UNIX_EPOCH};

use common::{Env, Heard, Recorded, Reply, TestServer, WsReply, chat, copilot, gemini, openai};
use common::{finish, opencode, streamed_text};
use serde_json::{Value, json};
use trama_core::{StopReason, Timestamp, TurnState};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use trama_runtime::{Prompt, RuntimeError, SettingsError, TurnOutcome};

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
    let file = env.runtime.instance().settings();
    fs::write(file, settings.to_string()).unwrap();
    env
}

/// Roda um turno numa thread nova com o modelo e devolve o texto e o desfecho.
async fn turn(env: &Env, model: &str) -> (String, TurnOutcome) {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let prompt = Prompt::text("Oi").with_model(model.parse().unwrap());
    let handle = env
        .runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap();
    let (events, outcome) = finish(handle).await;
    (streamed_text(&events), outcome)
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

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_id_with_a_dot_is_one_settings_key() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "local.test": {
        "api": "chat_completions",
        "base_url": server.base_url(),
    } } });
    let env = env_with(&server, &[], &settings).await;
    server.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "test-model" }] }),
    ));
    server.reply(chat_answer("Oi"));

    let (text, outcome) = turn(&env, "local.test/test-model").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    assert_eq!(paths(&server.requests()), ["/models", "/chat/completions"]);
}

fn paths(requests: &[Recorded]) -> Vec<String> {
    requests
        .iter()
        .map(|request| request.path.clone())
        .collect()
}

/// Os requests até o do stream do turno, inclusive. Os que vêm depois são
/// trabalho de segundo plano do fim do turno e, sob carga, podem chegar antes
/// de o teste ler a lista.
fn through_stream<'a>(requests: &'a [Recorded], stream: &str) -> &'a [Recorded] {
    let end = requests
        .iter()
        .position(|request| request.method == "POST" && request.path == stream)
        .unwrap_or_else(|| panic!("nenhum POST {stream}: {:?}", paths(requests)));
    &requests[..=end]
}

/// Uma resposta curta da Responses API: o texto e o fim.
fn responses_answer(text: &str) -> String {
    openai::created("resp_1")
        + &openai::message_item(0, "msg_1", &[text])
        + &openai::completed(
            "resp_1",
            json!([openai::message_json("msg_1", text)]),
            openai::usage_json(3, 0, 2),
        )
}

/// Uma resposta curta da Chat Completions.
fn chat_answer(text: &str) -> Reply {
    Reply::sse(
        chat::role()
            + &chat::content(text)
            + &chat::finish("stop")
            + &chat::usage_chunk(3, 0, 1)
            + &chat::done(),
    )
}

/// Guarda um login por assinatura válido por uma hora nas credenciais da instância.
fn signed_in(env: &Env, provider: &ProviderId, access: &str) {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let expires = Timestamp::from_millis(i64::try_from(now.as_millis()).unwrap() + 3_600_000);
    let tokens = OAuthTokens::new("rt-guardado")
        .with_access(access, Some(expires))
        .with_account("conta-1");
    Credentials::new(env.runtime.instance().dir(), env.keys.clone())
        .set(provider, Credential::OAuth(tokens))
        .unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_answers_over_the_websocket_with_the_effort_of_the_model() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "websocket_url": server.ws_url("/responses"),
        "catalog_url": server.base_url(),
    } } });
    let env = env_with(&server, &[("OPENAI_API_KEY", "chave-openai")], &settings).await;
    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.websocket(WsReply::events(&responses_answer("Oi")));

    let (text, outcome) = turn(&env, "openai/gpt-5.5[effort=high]").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    // Catalog lookups for auxiliary work may arrive after the WebSocket handshake.
    let (handshake, _) = requests
        .split_at_checked(3)
        .unwrap_or_else(|| panic!("requisições do turno incompletas: {:?}", paths(&requests)));
    assert_eq!(
        paths(handshake),
        ["/models", "/models?client_version=0.999.0", "/responses"]
    );
    assert_eq!(handshake[2].header("upgrade"), Some("websocket"));
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer chave-openai")
    );
    let Some((_, Heard::Message(create))) = server.heard().into_iter().next() else {
        panic!("o WebSocket não recebeu o request: {:?}", server.heard());
    };
    assert_eq!(create["type"], "response.create");
    assert_eq!(create["model"], "gpt-5.5");
    assert_eq!(create["max_output_tokens"], 32_000);
    assert_eq!(
        create["reasoning"],
        json!({ "effort": "high", "summary": "auto" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn openai_falls_back_to_sse_when_the_websocket_is_refused() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openai": {
        "base_url": server.base_url(),
        "websocket_url": server.ws_url("/responses"),
        "catalog_url": server.base_url(),
    } } });
    let env = env_with(&server, &[("OPENAI_API_KEY", "chave-openai")], &settings).await;
    server.reply(openai::listing(&["gpt-5.5"]));
    server.reply(openai::catalog(vec![]));
    server.refuse_websocket(Reply::json(500, json!({ "error": "sem websocket" })));
    server.reply(Reply::sse(responses_answer("Oi")));

    let (text, outcome) = turn(&env, "openai/gpt-5.5").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    let last = through_stream(&requests, "/responses").last().unwrap();
    assert_eq!(
        last.json()["reasoning"],
        json!({ "effort": "medium", "summary": "auto" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn chatgpt_answers_with_the_stored_login_on_the_codex_backend() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "chatgpt": { "base_url": server.base_url() } } });
    let variables = [("TRAMA_DISABLE_OPENAI_WEBSOCKET", "1")];
    let env = env_with(&server, &variables, &settings).await;
    signed_in(&env, &ProviderId::ChatGpt, "at-chatgpt");
    server.reply(openai::catalog(vec![openai::catalog_model(
        "gpt-6-luna",
        &["low", "medium"],
        Some("low"),
        400_000,
    )]));
    server.reply(Reply::sse(responses_answer("Oi")));

    let (text, outcome) = turn(&env, "chatgpt/gpt-6-luna").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(
        paths(&requests),
        ["/models?client_version=0.999.0", "/responses"]
    );
    let stream = &requests[1];
    assert_eq!(stream.header("authorization"), Some("Bearer at-chatgpt"));
    assert_eq!(stream.header("chatgpt-account-id"), Some("conta-1"));
    assert!(stream.json().get("max_output_tokens").is_none());
    assert_eq!(stream.json()["reasoning"]["effort"], "low");
}

#[tokio::test(flavor = "multi_thread")]
async fn grok_answers_with_the_stored_login_on_the_proxy() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "grok": { "base_url": server.base_url() } } });
    let env = env_with(&server, &[], &settings).await;
    signed_in(&env, &ProviderId::Grok, "at-grok");
    // The auxiliary requests, as the thread's title, may also list the models while or after
    // the turn runs: the listing answers each of them.
    server.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [{
                "model": "grok-4.6", "apiBackend": "responses", "contextWindow": 256_000,
                "reasoningEfforts": ["low", "high"], "reasoningEffort": "high"
            }] }),
        ),
    );
    server.reply(Reply::sse(responses_answer("Oi")));

    let (text, outcome) = turn(&env, "grok/grok-4.6[effort=low]").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(paths(&requests), ["/responses"]);
    assert!(server.fixed_requests()[0].received_at <= requests[0].received_at);
    assert_eq!(requests[0].header("authorization"), Some("Bearer at-grok"));
    assert_eq!(requests[0].json()["reasoning"]["effort"], "low");
}

#[tokio::test(flavor = "multi_thread")]
async fn copilot_answers_on_the_endpoint_of_the_account_with_the_api_of_the_model() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "copilot": {
        "github_url": server.base_url(),
        "github_api_url": server.base_url(),
    } } });
    let env = env_with(&server, &[("GH_COPILOT_TOKEN", "token-copilot")], &settings).await;
    server.reply(copilot::endpoint(&server.base_url()));
    server.reply(copilot::models(vec![copilot::listed(
        "gpt-6-copilot",
        &["/chat/completions"],
    )]));
    server.reply(chat_answer("Oi"));

    let (text, outcome) = turn(&env, "copilot/gpt-6-copilot").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let all = server.requests();
    let requests = through_stream(&all, "/chat/completions");
    assert_eq!(
        paths(requests),
        ["/graphql", "/models", "/chat/completions"]
    );
    assert_eq!(
        requests[2].header("authorization"),
        Some("Bearer token-copilot")
    );
    assert_eq!(requests[2].json()["max_tokens"], 64_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn gemini_answers_with_the_output_limit_of_its_listing() {
    let server = TestServer::start().await;
    let settings = json!({
        "providers": { "google": { "base_url": server.base_url() } },
        "turn_summary": { "enabled": false },
    });
    let env = env_with(&server, &[("GEMINI_API_KEY", "chave-gemini")], &settings).await;
    server.reply(Reply::json(
        200,
        json!({ "models": [{
            "name": "models/gemini-3.1-pro-preview", "displayName": "Gemini 3.1 Pro",
            "inputTokenLimit": 1_048_576, "outputTokenLimit": 65_536,
            "supportedGenerationMethods": ["generateContent"]
        }] }),
    ));
    server.reply(Reply::sse(gemini::last(
        "resp-1",
        json!([{ "text": "Oi" }]),
        "STOP",
        gemini::usage_metadata(3, 1),
    )));

    let (text, outcome) = turn(&env, "google/gemini-3.1-pro-preview").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(
        paths(&requests),
        [
            "/v1beta/models?pageSize=1000",
            "/v1beta/models/gemini-3.1-pro-preview:streamGenerateContent?alt=sse"
        ]
    );
    assert_eq!(requests[1].header("x-goog-api-key"), Some("chave-gemini"));
    assert_eq!(
        requests[1].json()["generationConfig"]["maxOutputTokens"],
        65_536
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_answers_on_chat_completions_with_a_model_id_that_has_a_slash() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openrouter": { "base_url": server.base_url() } } });
    let env = env_with(&server, &[("OPENROUTER_API_KEY", "chave-or")], &settings).await;
    // The auxiliary requests may also look up the model while the turn runs.
    server.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [{
                "id": "anthropic/claude-opus-5.5", "name": "Claude Opus 5.5",
                "context_length": 1_000_000, "top_provider": { "max_completion_tokens": 50_000 }
            }] }),
        ),
    );
    server.reply(chat_answer("Oi"));

    let (text, outcome) = turn(&env, "openrouter/anthropic/claude-opus-5.5").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(paths(&requests), ["/chat/completions"]);
    assert!(server.fixed_requests()[0].received_at <= requests[0].received_at);
    assert_eq!(requests[0].header("authorization"), Some("Bearer chave-or"));
    assert_eq!(requests[0].json()["model"], "anthropic/claude-opus-5.5");
    assert_eq!(requests[0].json()["max_tokens"], 50_000);
}

/// As settings do `OpenCode` no servidor de teste.
fn opencode_settings(server: &TestServer, id: &str) -> Value {
    json!({
        // The background summary can check the key again using its own provider.
        "turn_summary": { "enabled": false },
        "providers": { id: {
            "base_url": server.base_url(),
            "usage_url": format!("{}{}", server.base_url(), opencode::USAGE_PATH),
            "catalog_url": format!("{}{}", server.base_url(), opencode::CATALOG_PATH),
        } },
    })
}

/// O `OpenCode` lista o modelo no catálogo do plano e responde na Chat Completions.
fn opencode_script(server: &TestServer, plan: &str, model: &str) {
    server.reply(opencode::usage_ok());
    server.reply(opencode::listing(&[model]));
    server.reply(opencode::catalog(
        plan,
        "@ai-sdk/openai-compatible",
        json!({ model: opencode::catalog_model(model, model) }),
    ));
    server.reply(chat_answer("Oi"));
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_go_answers_with_the_key_of_the_environment() {
    // O OpenCode lista em `/v1/models`, o caminho da listagem da Anthropic do ambiente.
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let settings = opencode_settings(&server, "opencode-go");
    let env = env_with(&anthropic, &[("OPENCODE_GO_API_KEY", "sk-go")], &settings).await;
    opencode_script(&server, "opencode-go", "kimi-k3");

    let (text, outcome) = turn(&env, "opencode-go/kimi-k3").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(
        paths(&requests),
        [
            "/zen/go/v1/usage",
            "/v1/models",
            "/api.json",
            "/v1/chat/completions"
        ]
    );
    assert_eq!(requests[3].header("authorization"), Some("Bearer sk-go"));
    assert_eq!(requests[3].json()["max_tokens"], 32_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn opencode_zen_answers_with_the_key_the_opencode_cli_keeps_in_the_home() {
    let (anthropic, server) = (TestServer::start().await, TestServer::start().await);
    let settings = opencode_settings(&server, "opencode");
    let env = env_with(&anthropic, &[], &settings).await;
    let auth = env.home().join(".local/share/opencode/auth.json");
    fs::create_dir_all(auth.parent().unwrap()).unwrap();
    fs::write(
        &auth,
        json!({ "opencode": { "type": "api", "key": "sk-zen-do-cli" } }).to_string(),
    )
    .unwrap();
    opencode_script(&server, "opencode", "qwen3-coder");

    let (text, outcome) = turn(&env, "opencode/qwen3-coder").await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(
        requests[3].header("authorization"),
        Some("Bearer sk-zen-do-cli")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_with_a_preset_answers_with_the_key_and_the_headers_of_the_settings() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "ollama-casa": {
        "preset": "ollama",
        "base_url": server.base_url(),
        "headers": { "x-sessao": "{thread_id}" },
    } } });
    let env = env_with(&server, &[("OLLAMA_API_KEY", "chave-ollama")], &settings).await;
    server.reply(Reply::json(
        200,
        json!({ "object": "list", "data": [{ "id": chat::MODEL, "object": "model" }] }),
    ));
    server.reply(chat_answer("Oi"));

    let (text, outcome) = turn(&env, &format!("ollama-casa/{}", chat::MODEL)).await;

    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    let requests = server.requests();
    assert_eq!(paths(&requests), ["/models", "/chat/completions"]);
    let stream = &requests[1];
    assert_eq!(stream.header("authorization"), Some("Bearer chave-ollama"));
    let thread = outcome.turn.thread_id.to_string();
    assert_eq!(stream.header("x-sessao"), Some(thread.as_str()));
    assert_eq!(stream.json()["max_tokens"], 32_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_custom_provider_with_an_api_and_the_anthropic_address_come_from_the_settings() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": {
        "anthropic": { "base_url": server.base_url() },
        "meu": { "api": "responses", "base_url": format!("{}/meu", server.base_url()) },
    } });
    let env = env_with(&server, &[("ANTHROPIC_API_KEY", "chave")], &settings).await;
    server.reply(openai::listing(&["modelo-meu"]));
    server.reply(Reply::sse(responses_answer("Oi")));

    let refused = {
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();
        let prompt = Prompt::text("Oi").with_model("anthropic/fora-do-catalogo".parse().unwrap());
        env.runtime
            .start_thread(opened.opened.checkout.id, prompt)
            .await
    };
    let (text, outcome) = turn(&env, "meu/modelo-meu").await;

    assert!(
        matches!(refused, Err(RuntimeError::UnknownModel { .. })),
        "{refused:?}"
    );
    assert_completed(&outcome);
    assert_eq!(text, "Oi");
    assert_eq!(paths(&server.requests()), ["/meu/models", "/meu/responses"]);
    // O título do provider custom usa o modelo padrão da Anthropic (H19). O resumo do turno
    // pode ler o mesmo catálogo, então a fila de títulos comprova qual pedido saiu.
    env.runtime.wait_titles().await;
    let anthropic = server.fixed_requests();
    assert!(anthropic.len() >= 2);
    for request in &anthropic {
        assert_eq!(request.header("x-api-key"), Some("chave"));
    }
    let titles = server.side_requests();
    assert_eq!(paths(&titles), ["/v1/messages"]);
    assert_eq!(titles[0].header("x-api-key"), Some("chave"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_section_that_does_not_make_a_provider_is_refused_as_usage() {
    let server = TestServer::start().await;

    // Cada provider num arquivo próprio: o schema recusa o arquivo inteiro com a chave que não
    // existe.
    for (model, section, reason) in [
        (
            "sem-api/modelo",
            json!({ "base_url": server.base_url() }),
            "`preset`",
        ),
        (
            "com-erro/modelo",
            json!({ "preset": "ollama", "base_url": server.base_url(), "chave": "x" }),
            "chave",
        ),
        (
            "header-ruim/modelo",
            json!({ "preset": "ollama", "headers": { "x invalido": "1" } }),
            "x invalido",
        ),
    ] {
        let provider = model.split('/').next().unwrap();
        let settings = json!({ "providers": { provider: section } });
        let env = env_with(&server, &[], &settings).await;
        let opened = env.runtime.open_workspace(env.project()).await.unwrap();
        let prompt = Prompt::text("Oi").with_model(model.parse().unwrap());
        let refused = env
            .runtime
            .start_thread(opened.opened.checkout.id, prompt)
            .await;

        let Err(RuntimeError::Settings(error @ SettingsError::Invalid { .. })) = &refused else {
            panic!("{model} foi aceito: {refused:?}");
        };
        let key = format!("`providers.{provider}`");
        assert!(error.to_string().contains(&key), "{error}");
        assert!(error.to_string().contains(reason), "{model}: {error}");
    }
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_routes_to_the_allowed_providers_in_the_order_of_the_settings() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openrouter": {
        "base_url": server.base_url(),
        "allowed_providers": ["deepinfra", "fireworks"],
        "provider_order": "throughput",
    } } });
    let env = env_with(&server, &[("OPENROUTER_API_KEY", "chave-or")], &settings).await;
    server.always(
        "GET",
        "/models",
        Reply::json(
            200,
            json!({ "data": [{ "id": "moonshotai/kimi-k3", "context_length": 200_000 }] }),
        ),
    );
    server.reply(chat_answer("Oi"));

    let (_, outcome) = turn(&env, "openrouter/moonshotai/kimi-k3").await;

    assert_completed(&outcome);
    let body = server.requests()[0].json();
    assert_eq!(
        body["provider"],
        json!({ "only": ["deepinfra", "fireworks"], "sort": "throughput" })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn openrouter_without_routing_settings_sends_no_provider_preferences() {
    let server = TestServer::start().await;
    let settings = json!({ "providers": { "openrouter": {
        "base_url": server.base_url(),
        "provider_order": "default",
    } } });
    let env = env_with(&server, &[("OPENROUTER_API_KEY", "chave-or")], &settings).await;
    server.always(
        "GET",
        "/models",
        Reply::json(200, json!({ "data": [{ "id": "moonshotai/kimi-k3" }] })),
    );
    server.reply(chat_answer("Oi"));

    let (_, outcome) = turn(&env, "openrouter/moonshotai/kimi-k3").await;

    assert_completed(&outcome);
    assert!(server.requests()[0].json().get("provider").is_none());
}
