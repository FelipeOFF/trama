//! O contrato com a API real da `OpenAI`. Desligado por padrão: custa tokens.
//!
//! ```sh
//! OPENAI_API_KEY=… cargo test -p trama-llm --test integration -- --ignored openai_real::
//! ```
//!
//! `OPENAI_MODEL` troca o modelo, que é um com raciocínio. Sem `OPENAI_API_KEY`, os testes
//! avisam e passam sem chamar a API.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{blocks, collect_within, message};
use serde_json::json;
use trama_core::{ContentBlock, Reasoning, Role, StopReason, ThreadId};
use trama_llm::{
    CancellationToken, Effort, OpenAi, Outcome, Provider, Request, RetryPolicy, StreamEnd,
    StreamEvent, Thinking, ToolDefinition,
};

const DEFAULT_MODEL: &str = "gpt-5.6";

fn model() -> String {
    std::env::var("OPENAI_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned())
}

fn key() -> Option<String> {
    let key = std::env::var("OPENAI_API_KEY").ok();
    if key.is_none() {
        eprintln!("OPENAI_API_KEY is not set; skipping the real API test");
    }
    key
}

async fn end_of(provider: &OpenAi, request: Request) -> (Vec<StreamEvent>, StreamEnd) {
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

#[tokio::test]
#[ignore = "fala com a API real da OpenAI; rode com OPENAI_API_KEY e --ignored"]
async fn the_real_api_answers_a_turn_in_stream() {
    let Some(key) = key() else { return };
    let request = Request::new(
        model(),
        vec![message(
            Role::User,
            "Responda só com a palavra trama, em minúsculas.",
        )],
        2048,
    );

    let (events, end) = end_of(&OpenAi::new(key), request).await;

    assert!(
        matches!(events.first(), Some(StreamEvent::MessageStart { .. })),
        "{events:?}"
    );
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
#[ignore = "fala com a API real da OpenAI; rode com OPENAI_API_KEY e --ignored"]
async fn the_real_api_calls_a_tool_and_takes_the_encrypted_reasoning_back() {
    let Some(key) = key() else { return };
    let provider = OpenAi::new(key);
    let ask = message(
        Role::User,
        "Use a tool read_file para ler o arquivo src/main.rs e diga a primeira linha.",
    );
    let tools = vec![ToolDefinition {
        name: "read_file".to_owned(),
        description: "Lê um arquivo do checkout.".to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": { "path": { "type": "string" } },
            "required": ["path"]
        }),
    }];
    let mut first = Request::new(model(), vec![ask.clone()], 4096);
    first.tools = tools.clone();
    first.thinking = Thinking::Adaptive {
        effort: Some(Effort::Low),
    };

    let (events, end) = end_of(&provider, first.clone()).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        },
        "{events:?}"
    );
    assert!(
        end.content
            .iter()
            .any(|block| matches!(block, ContentBlock::Thinking(Reasoning::Responses { .. }))),
        "o raciocínio cifrado não veio: {events:?}"
    );
    let call_id = end
        .content
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } if name == "read_file" => {
                assert_eq!(input, &json!({ "path": "src/main.rs" }), "{events:?}");
                Some(id.clone())
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("a tool não foi chamada: {events:?}"));

    let mut second = first;
    second.messages = vec![
        ask,
        blocks(Role::Assistant, end.content.clone()),
        blocks(
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: call_id,
                content: "fn main() {}".to_owned(),
                is_error: false,
            }],
        ),
    ];
    let (events, end) = end_of(&provider, second).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
}

#[tokio::test]
#[ignore = "fala com a API real da OpenAI; rode com OPENAI_API_KEY e --ignored"]
async fn the_real_api_lists_the_models() {
    let Some(key) = key() else { return };

    let models = OpenAi::new(key).models().await.unwrap();

    assert!(
        models.iter().any(|listed| listed.id == model()),
        "{} não está na listagem: {models:?}",
        model()
    );
}

#[tokio::test]
#[ignore = "fala com a API real da OpenAI; rode com OPENAI_API_KEY e --ignored"]
async fn the_real_api_answers_two_turns_of_a_thread_over_the_websocket() {
    let Some(key) = key() else { return };
    // O SSE aponta para um endereço sem servidor: se o WebSocket falhar, o fallback falha também.
    let provider = OpenAi::new(key)
        .with_base_url("http://127.0.0.1:9/v1")
        .with_retry(RetryPolicy::never())
        .with_env(|_| None);
    let thread = ThreadId::new();
    let ask = message(
        Role::User,
        "Responda só com a palavra trama, em minúsculas.",
    );
    let mut first = Request::new(model(), vec![ask.clone()], 2048);
    first.thread = Some(thread);

    let (events, end) = end_of(&provider, first.clone()).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
    let mut second = first;
    second.messages = vec![
        ask,
        blocks(Role::Assistant, end.content),
        message(Role::User, "Agora responda só com a palavra fio."),
    ];
    let (events, end) = end_of(&provider, second).await;
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
}
