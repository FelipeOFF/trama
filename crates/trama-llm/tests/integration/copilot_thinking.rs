//! O raciocínio dos modelos do Copilot, como na referência: as capacidades de
//! `capabilities.supports` da listagem e o pedido de raciocínio na API de cada modelo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::copilot::{credentials, listed, models, provider, signed_in};
use common::{Recorded, Reply, TestServer, anthropic, chat, collect, message, openai};
use serde_json::{Value, json};
use trama_core::Role;
use trama_llm::{Api, CancellationToken, Effort, Model, Provider, Request, Thinking, ThinkingMode};

const HOUR: Duration = Duration::from_secs(3600);

/// Um modelo da listagem com estas capacidades em `supports` e este limite de saída.
fn supporting(id: &str, endpoint: &str, supports: Value, max_output: u64) -> Value {
    let mut model = listed(id, &[endpoint]);
    let capabilities = &mut model["capabilities"];
    for (name, value) in supports.as_object().unwrap() {
        capabilities["supports"][name] = value.clone();
    }
    capabilities["limits"]["max_output_tokens"] = json!(max_output);
    model
}

#[tokio::test]
#[allow(
    clippy::too_many_lines,
    reason = "A matriz de eventos e resultados fica junto da asserção que descreve o protocolo."
)]
async fn the_listing_gives_each_model_the_thinking_its_capabilities_support() {
    let server = TestServer::start().await;
    server.reply(models(vec![
        supporting(
            "claude-opus-5.5",
            "/v1/messages",
            json!({
                "adaptive_thinking": true,
                "reasoning_effort": ["low", "medium", "high", "xhigh", "max", "ultra"]
            }),
            64_000,
        ),
        supporting(
            "claude-sonnet-5",
            "/v1/messages",
            json!({ "thinking": true, "min_thinking_budget": 1024, "max_thinking_budget": 32_000 }),
            64_000,
        ),
        supporting(
            "claude-haiku-5",
            "/v1/messages",
            json!({ "thinking": true, "max_thinking_budget": 8000 }),
            64_000,
        ),
        supporting(
            "gemini-4-pro",
            "/chat/completions",
            json!({ "thinking": true }),
            4096,
        ),
        supporting(
            "gpt-6-codex",
            "/responses",
            json!({ "reasoning_effort": ["low", "medium", "high"] }),
            64_000,
        ),
        supporting(
            "gpt-6-mini",
            "/chat/completions",
            json!({ "reasoning_effort": ["low", "medium"] }),
            64_000,
        ),
        supporting("gpt-4o", "/chat/completions", json!({}), 16_000),
    ]));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);

    let listed = provider(&server, &credentials).models().await.unwrap();

    let thinking: Vec<_> = listed
        .iter()
        .map(|model| {
            (
                model.id.as_str(),
                model.thinking,
                model.efforts.clone(),
                model.default_effort,
            )
        })
        .collect();
    let all = vec![
        Effort::Low,
        Effort::Medium,
        Effort::High,
        Effort::XHigh,
        Effort::Max,
    ];
    assert_eq!(
        thinking,
        [
            // O padrão é `high`, quando o modelo aceita; um nível desconhecido fica de fora.
            (
                "claude-opus-5.5",
                ThinkingMode::Adaptive,
                all,
                Some(Effort::High)
            ),
            // O orçamento é o mínimo de 16 mil, até o máximo do modelo e abaixo do limite de saída.
            (
                "claude-sonnet-5",
                ThinkingMode::Budget { tokens: 16_000 },
                vec![],
                None
            ),
            (
                "claude-haiku-5",
                ThinkingMode::Budget { tokens: 8000 },
                vec![],
                None
            ),
            (
                "gemini-4-pro",
                ThinkingMode::Budget { tokens: 4095 },
                vec![],
                None
            ),
            (
                "gpt-6-codex",
                ThinkingMode::Adaptive,
                vec![Effort::Low, Effort::Medium, Effort::High],
                Some(Effort::High)
            ),
            (
                "gpt-6-mini",
                ThinkingMode::Adaptive,
                vec![Effort::Low, Effort::Medium],
                None
            ),
            ("gpt-4o", ThinkingMode::None, vec![], None),
        ]
    );
}

/// O request de modelo que um turno com `thinking` manda ao modelo `id` desta API.
async fn sent(id: &str, endpoint: &str, script: String, thinking: Thinking) -> Recorded {
    let server = TestServer::start().await;
    server.reply(models(vec![listed(id, &[endpoint])]));
    server.reply(Reply::sse(script));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);
    let mut request = Request::new(id, vec![message(Role::User, "oi")], 32_000);
    request.thinking = thinking;

    collect(provider(&server, &credentials).stream(request, CancellationToken::new())).await;

    let requests = server.requests();
    assert_eq!(requests[1].path, endpoint);
    requests[1].clone()
}

async fn messages(thinking: Thinking) -> Recorded {
    let script = anthropic::message_start("msg_1", 5)
        + &anthropic::text_block(0, &["olá"])
        + &anthropic::message_end("end_turn", 1);
    sent("claude-opus-5.5", "/v1/messages", script, thinking).await
}

#[tokio::test]
async fn the_messages_request_asks_for_the_thinking_and_the_beta_only_with_a_budget() {
    let adaptive = messages(Thinking::Adaptive {
        effort: Some(Effort::XHigh),
    })
    .await;
    let budget = messages(Thinking::Budget { tokens: 16_000 }).await;
    let off = messages(Thinking::Unrequested).await;

    assert_eq!(
        adaptive.json()["thinking"],
        json!({ "type": "adaptive", "display": "summarized" })
    );
    assert_eq!(
        adaptive.json()["output_config"],
        json!({ "effort": "xhigh" })
    );
    assert_eq!(adaptive.header("anthropic-beta"), None);
    assert_eq!(
        budget.json()["thinking"],
        json!({ "type": "enabled", "budget_tokens": 16_000, "display": "summarized" })
    );
    assert_eq!(
        budget.header("anthropic-beta"),
        Some("interleaved-thinking-2025-05-14")
    );
    assert_eq!(off.json().get("thinking"), None);
    assert_eq!(off.header("anthropic-beta"), None);
}

async fn responses(thinking: Thinking) -> Value {
    let script = openai::created("resp_1")
        + &openai::message_item(0, "msg_1", &["olá"])
        + &openai::completed(
            "resp_1",
            json!([openai::message_json("msg_1", "olá")]),
            openai::usage_json(5, 0, 1),
        );
    sent("gpt-6-codex", "/responses", script, thinking)
        .await
        .json()
}

#[tokio::test]
async fn the_responses_request_asks_for_the_detailed_summary_and_medium_without_an_effort() {
    let high = responses(Thinking::Adaptive {
        effort: Some(Effort::High),
    })
    .await;
    let without_effort = responses(Thinking::Adaptive { effort: None }).await;
    let off = responses(Thinking::Unrequested).await;

    assert_eq!(
        high["reasoning"],
        json!({ "effort": "high", "summary": "detailed" })
    );
    assert_eq!(
        without_effort["reasoning"],
        json!({ "effort": "medium", "summary": "detailed" })
    );
    assert_eq!(off.get("reasoning"), None);
}

async fn chat_completions(thinking: Thinking) -> Value {
    let script = chat::role() + &chat::content("olá") + &chat::finish("stop") + &chat::done();
    sent("gemini-4-pro", "/chat/completions", script, thinking)
        .await
        .json()
}

#[tokio::test]
async fn the_chat_completions_request_carries_the_thinking_budget_only_with_a_budget() {
    let budget = chat_completions(Thinking::Budget { tokens: 8000 }).await;
    let adaptive = chat_completions(Thinking::Adaptive {
        effort: Some(Effort::Low),
    })
    .await;
    let off = chat_completions(Thinking::Unrequested).await;

    assert_eq!(budget["thinking_budget"], json!(8000));
    assert_eq!(adaptive.get("thinking_budget"), None);
    assert_eq!(adaptive.get("reasoning_effort"), None);
    assert_eq!(off.get("thinking_budget"), None);
}

#[tokio::test]
async fn the_thinking_of_a_listed_model_reaches_its_request() {
    let server = TestServer::start().await;
    server.reply(models(vec![supporting(
        "gpt-6-codex",
        "/responses",
        json!({ "reasoning_effort": ["low", "medium", "high"] }),
        64_000,
    )]));
    server.reply(Reply::sse(
        openai::created("resp_1")
            + &openai::completed("resp_1", json!([]), openai::usage_json(5, 0, 1)),
    ));
    let (_dir, credentials) = credentials();
    signed_in(&server, &credentials, "ghu_acesso", HOUR);
    let provider = provider(&server, &credentials);
    let listed: Vec<Model> = provider.models().await.unwrap();
    assert_eq!(listed[0].api, Some(Api::Responses));
    let mut request = Request::new("gpt-6-codex", vec![message(Role::User, "oi")], 1024);
    request.thinking = listed[0].thinking_with(None);

    collect(provider.stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[1].json()["reasoning"],
        json!({ "effort": "high", "summary": "detailed" })
    );
}
