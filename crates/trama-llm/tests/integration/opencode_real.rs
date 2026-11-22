//! O contrato com o `OpenCode` Zen e o Go reais. Desligado por padrão: custa tokens.
//!
//! ```sh
//! OPENCODE_API_KEY=… OPENCODE_GO_API_KEY=… cargo test -p trama-llm --test integration -- --ignored opencode_real::
//! ```
//!
//! `OPENCODE_API_KEY` é a chave do Zen só para este teste; o provider lê a do Zen nas credenciais
//! ou no `auth.json` do CLI. Cada teste confere a chave, lista os modelos e manda um turno ao
//! primeiro modelo de cada API. Sem a variável, o teste avisa e passa sem chamar o serviço.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::{collect_within, message};
use trama_core::{ContentBlock, Role, StopReason};
use trama_llm::opencode::OpenCode;
use trama_llm::{Api, CancellationToken, Outcome, Provider, Request, StreamEvent};

/// Confere a chave, lista os modelos e manda um turno ao primeiro modelo de cada API.
async fn every_api_answers(provider: OpenCode) {
    provider.check_key().await.expect("a chave foi recusada");
    let models = provider.models().await.expect("a listagem falhou");
    assert!(!models.is_empty(), "o serviço não listou modelos");
    for api in [
        Api::ChatCompletions,
        Api::Responses,
        Api::Messages,
        Api::Gemini,
    ] {
        let Some(model) = models.iter().find(|model| model.api == Some(api)) else {
            eprintln!("no model on {api:?}; skipping it");
            continue;
        };
        let request = Request::new(
            model.id.clone(),
            vec![message(
                Role::User,
                "Responda só com a palavra trama, em minúsculas.",
            )],
            1024,
        );
        let events = collect_within(
            provider.stream(request, CancellationToken::new()),
            Duration::from_secs(120),
        )
        .await;
        let Some(StreamEvent::End(end)) = events.last() else {
            panic!(
                "o stream de {} não terminou com o fim: {events:?}",
                model.id
            );
        };
        assert_eq!(
            end.outcome,
            Outcome::Completed {
                stop: StopReason::EndTurn
            },
            "{}: {end:?}",
            model.id
        );
        let answer: String = end
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text { text } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert!(
            answer.to_lowercase().contains("trama"),
            "{}: {answer}",
            model.id
        );
    }
}

#[tokio::test]
#[ignore = "fala com o OpenCode Zen real; rode com OPENCODE_API_KEY e --ignored"]
async fn the_real_zen_answers_on_each_api() {
    let Ok(key) = std::env::var("OPENCODE_API_KEY") else {
        eprintln!("OPENCODE_API_KEY is not set; skipping the real OpenCode Zen test");
        return;
    };
    every_api_answers(OpenCode::zen(key)).await;
}

#[tokio::test]
#[ignore = "fala com o OpenCode Go real; rode com OPENCODE_GO_API_KEY e --ignored"]
async fn the_real_go_answers_on_each_api() {
    let Ok(key) = std::env::var("OPENCODE_GO_API_KEY") else {
        eprintln!("OPENCODE_GO_API_KEY is not set; skipping the real OpenCode Go test");
        return;
    };
    every_api_answers(OpenCode::go(key)).await;
}
