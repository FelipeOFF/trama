//! O contrato com a API real do `OpenRouter` e com um provider custom real. Desligados por
//! padrão: custam tokens ou pedem um servidor rodando.
//!
//! ```sh
//! OPENROUTER_API_KEY=… cargo test -p trama-llm --test integration -- --ignored openrouter_real::
//! TRAMA_CUSTOM_BASE_URL=http://localhost:11434/v1 TRAMA_CUSTOM_MODEL=qwen3:8b \
//!     cargo test -p trama-llm --test integration -- --ignored openrouter_real::
//! ```
//!
//! `OPENROUTER_MODEL` troca o modelo do `OpenRouter`. Sem a variável de cada um, o teste avisa e
//! passa sem chamar nada.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{collect_within, message};
use serde_json::json;
use trama_core::{ContentBlock, Role, StopReason};
use trama_llm::custom::{CustomApi, CustomProvider};
use trama_llm::{
    CancellationToken, OpenRouter, Outcome, Provider, Request, StreamEnd, StreamEvent,
    ToolDefinition,
};

const DEFAULT_MODEL: &str = "openai/gpt-5.6-mini";

fn variable(name: &str) -> Option<String> {
    let value = std::env::var(name).ok();
    if value.is_none() {
        eprintln!("{name} is not set; skipping the real API test");
    }
    value
}

async fn end_of(provider: &impl Provider, request: Request) -> (Vec<StreamEvent>, StreamEnd) {
    let events = collect_within(
        provider.stream(request, CancellationToken::new()),
        Duration::from_secs(180),
    )
    .await;
    let Some(StreamEvent::End(end)) = events.last().cloned() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    (events, end)
}

fn answer(end: &StreamEnd) -> String {
    end.content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
#[ignore = "fala com a API real do OpenRouter; rode com OPENROUTER_API_KEY e --ignored"]
async fn the_real_openrouter_answers_a_turn_and_calls_a_tool() {
    let Some(key) = variable("OPENROUTER_API_KEY") else {
        return;
    };
    let model = std::env::var("OPENROUTER_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
    let openrouter = OpenRouter::new(key);
    let text = Request::new(
        model.clone(),
        vec![message(
            Role::User,
            "Responda só com a palavra trama, em minúsculas.",
        )],
        256,
    );
    let mut tool = Request::new(
        model,
        vec![message(Role::User, "Leia o arquivo README.md com a tool.")],
        256,
    );
    tool.tools = vec![ToolDefinition {
        name: "read".to_owned(),
        description: "Lê um arquivo do checkout".to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];

    let (events, end) = end_of(&openrouter, text).await;
    let (tool_events, tool_end) = end_of(&openrouter, tool).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
    assert_eq!(answer(&end).trim(), "trama", "{events:?}");
    assert!(
        end.usage.is_some_and(|usage| usage.output > 0),
        "{events:?}"
    );
    assert_eq!(
        tool_end.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        },
        "{tool_events:?}"
    );
    assert!(
        tool_end.content.iter().any(|block| matches!(
            block,
            ContentBlock::ToolUse { name, input, .. } if name == "read" && input["path"].is_string()
        )),
        "{tool_events:?}"
    );
}

#[tokio::test]
#[ignore = "fala com um servidor real; rode com TRAMA_CUSTOM_BASE_URL, TRAMA_CUSTOM_MODEL e --ignored"]
async fn a_real_custom_server_answers_a_turn() {
    let (Some(base_url), Some(model)) = (
        variable("TRAMA_CUSTOM_BASE_URL"),
        variable("TRAMA_CUSTOM_MODEL"),
    ) else {
        return;
    };
    let mut custom = CustomProvider::new("teste-real", base_url, CustomApi::ChatCompletions);
    if let Ok(key) = std::env::var("TRAMA_CUSTOM_API_KEY") {
        custom = custom.with_api_key(key);
    }
    let request = Request::new(
        model,
        vec![message(Role::User, "Responda só com a palavra trama.")],
        512,
    );

    let (events, end) = end_of(&custom, request).await;

    assert!(
        matches!(end.outcome, Outcome::Completed { .. }),
        "{events:?}"
    );
    assert!(answer(&end).to_lowercase().contains("trama"), "{events:?}");
}
