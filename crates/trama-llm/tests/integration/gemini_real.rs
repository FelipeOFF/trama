//! O contrato com a API real do Gemini. Desligado por padrão: custa tokens.
//!
//! ```sh
//! GEMINI_API_KEY=… cargo test -p trama-llm --test integration -- --ignored gemini_real::
//! ```
//!
//! `GEMINI_MODEL` troca o modelo. Sem `GEMINI_API_KEY`, os testes avisam e passam sem chamar a
//! API.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{blocks, collect_within, message};
use serde_json::json;
use trama_core::{ContentBlock, Reasoning, Role, StopReason};
use trama_llm::{
    CancellationToken, Gemini, Outcome, Provider, Request, StreamEnd, StreamEvent, ToolDefinition,
};

/// Um modelo que exige a assinatura de volta na function call.
const DEFAULT_MODEL: &str = "gemini-3-flash-preview";

fn setup() -> Option<(Gemini, String)> {
    let Ok(key) = std::env::var("GEMINI_API_KEY") else {
        eprintln!("GEMINI_API_KEY is not set; skipping the real API test");
        return None;
    };
    let model = std::env::var("GEMINI_MODEL").unwrap_or_else(|_| DEFAULT_MODEL.to_owned());
    Some((Gemini::new(key), model))
}

async fn finished(provider: &Gemini, request: Request) -> StreamEnd {
    let events = collect_within(
        provider.stream(request, CancellationToken::new()),
        Duration::from_secs(120),
    )
    .await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[tokio::test]
#[ignore = "fala com a API real do Gemini; rode com GEMINI_API_KEY e --ignored"]
async fn the_real_api_answers_a_turn_in_stream() {
    let Some((provider, model)) = setup() else {
        return;
    };
    let request = Request::new(
        model,
        vec![message(
            Role::User,
            "Responda só com a palavra trama, em minúsculas.",
        )],
        2048,
    );

    let end = finished(&provider, request).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{end:?}"
    );
    let answer: String = end
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(answer.contains("trama"), "{end:?}");
    assert!(
        end.usage
            .is_some_and(|usage| usage.input > 0 && usage.output > 0)
    );
}

#[tokio::test]
#[ignore = "fala com a API real do Gemini; rode com GEMINI_API_KEY e --ignored"]
async fn the_real_api_takes_back_the_signature_of_its_function_call() {
    let Some((provider, model)) = setup() else {
        return;
    };
    let weather = ToolDefinition {
        name: "clima".to_owned(),
        description: "A temperatura atual de uma cidade, em graus Celsius.".to_owned(),
        input_schema: json!({
            "type": "object",
            "properties": { "cidade": { "type": "string" } },
            "required": ["cidade"],
        }),
    };
    let question = message(
        Role::User,
        "Use a tool clima para saber a temperatura em Lisboa e me diga o número.",
    );
    let mut request = Request::new(model.clone(), vec![question.clone()], 2048);
    request.tools = vec![weather.clone()];

    let first = finished(&provider, request).await;

    assert_eq!(
        first.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        },
        "{first:?}"
    );
    let call_id = first
        .content
        .iter()
        .find_map(|block| match block {
            ContentBlock::ToolUse { id, name, .. } if name == "clima" => Some(id.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("o modelo não chamou a tool: {first:?}"));
    assert!(
        first.content.iter().any(|block| matches!(
            block,
            ContentBlock::Thinking(Reasoning::Gemini { signature, .. }) if !signature.is_empty()
        )),
        "a function call veio sem assinatura: {first:?}"
    );

    let result = blocks(
        Role::User,
        vec![ContentBlock::ToolResult {
            tool_use_id: call_id,
            content: "23".to_owned(),
            is_error: false,
        }],
    );
    let mut follow_up = Request::new(
        model,
        vec![question, blocks(Role::Assistant, first.content), result],
        2048,
    );
    follow_up.tools = vec![weather];

    let second = finished(&provider, follow_up).await;

    assert_eq!(
        second.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{second:?}"
    );
}

#[tokio::test]
#[ignore = "fala com a API real do Gemini; rode com GEMINI_API_KEY e --ignored"]
async fn the_real_api_lists_models_that_generate_content() {
    let Some((provider, model)) = setup() else {
        return;
    };

    let models = provider.models().await.expect("a listagem falhou");

    assert!(
        models.iter().any(|listed| listed.id == model),
        "{model} fora da listagem: {models:?}"
    );
}
