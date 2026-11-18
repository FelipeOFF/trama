//! O contrato com a API real da Anthropic. Desligado por padrão: custa tokens.
//!
//! ```sh
//! ANTHROPIC_API_KEY=… cargo test -p trama-llm --test anthropic_real -- --ignored
//! ```

mod common;

use std::time::Duration;

use common::{collect_within, message};
use serde_json::json;
use trama_core::{ContentBlock, Role, StopReason};
use trama_llm::{
    Anthropic, CancellationToken, Outcome, Provider, Request, StreamEvent, ToolDefinition,
};

#[tokio::test]
#[ignore = "fala com a API real da Anthropic; rode com ANTHROPIC_API_KEY e --ignored"]
async fn the_real_api_answers_a_turn_in_stream() {
    let Ok(key) = std::env::var("ANTHROPIC_API_KEY") else {
        eprintln!("ANTHROPIC_API_KEY is not set; skipping the real API test");
        return;
    };
    let request = Request::new(
        "claude-opus-5-5",
        vec![message(
            Role::User,
            "Responda só com a palavra trama, em minúsculas.",
        )],
        2048,
    );

    let events = collect_within(
        Anthropic::new(key).stream(request, CancellationToken::new()),
        Duration::from_secs(120),
    )
    .await;

    assert!(
        matches!(events.first(), Some(StreamEvent::MessageStart { .. })),
        "{events:?}"
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
    let answer: String = end
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(answer.to_lowercase().contains("trama"), "{answer:?}");
    let usage = end.usage.expect("a API não informou o uso");
    assert!(usage.input > 0 && usage.output > 0, "{usage:?}");
}

#[tokio::test]
#[ignore = "fala com a API real da Anthropic; rode com ANTHROPIC_API_KEY e --ignored"]
async fn the_real_api_calls_a_tool_with_a_valid_input() {
    let Ok(key) = std::env::var("ANTHROPIC_API_KEY") else {
        eprintln!("ANTHROPIC_API_KEY is not set; skipping the real API test");
        return;
    };
    let mut request = Request::new(
        "claude-opus-5-5",
        vec![message(
            Role::User,
            "Use a tool read_file para ler o arquivo src/main.rs.",
        )],
        2048,
    );
    request.tools = vec![ToolDefinition {
        name: "read_file".to_owned(),
        description: "Lê um arquivo do checkout.".to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];

    let events = collect_within(
        Anthropic::new(key).stream(request, CancellationToken::new()),
        Duration::from_secs(120),
    )
    .await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        },
        "{events:?}"
    );
    let call = events.iter().find_map(|event| match event {
        StreamEvent::ToolUseDone { name, input, .. } if name == "read_file" => Some(input),
        _ => None,
    });
    assert_eq!(call, Some(&json!({ "path": "src/main.rs" })), "{events:?}");
}
