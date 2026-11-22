//! O catálogo de modelos do Gemini, pela listagem da API, contra o servidor local de teste.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::gemini::provider;
use common::{Reply, TestServer};
use serde_json::{Value, json};
use trama_llm::{Effort, Model, Provider, ThinkingMode};

/// Um modelo como a listagem o descreve.
fn listed(id: &str, input: u64, output: u32, thinking: bool) -> Value {
    json!({
        "name": format!("models/{id}"),
        "baseModelId": id,
        "version": "001",
        "displayName": format!("Nome de {id}"),
        "description": "Um modelo.",
        "inputTokenLimit": input,
        "outputTokenLimit": output,
        "supportedGenerationMethods": ["generateContent", "countTokens"],
        "thinking": thinking,
    })
}

async fn models_of(listing: Vec<Value>) -> Vec<Model> {
    let server = TestServer::start().await;
    server.reply(Reply::json(200, json!({ "models": listing })));
    provider(&server).models().await.unwrap()
}

#[tokio::test]
async fn the_models_come_from_every_page_of_the_listing_with_the_key() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({
            "models": [listed("gemini-3.8-flash", 1_048_576, 65_536, true)],
            "nextPageToken": "pagina-2",
        }),
    ));
    server.reply(Reply::json(
        200,
        json!({ "models": [listed("gemini-2.0-flash", 1_048_576, 8_192, false)] }),
    ));

    let models = provider(&server).models().await.unwrap();

    assert_eq!(
        models[..],
        [
            Model {
                display_name: "Nome de gemini-3.8-flash".to_owned(),
                context_window: Some(1_048_576),
                max_output_tokens: Some(65_536),
                thinking: ThinkingMode::Adaptive,
                efforts: vec![Effort::Low, Effort::Medium, Effort::High],
                ..Model::new("gemini-3.8-flash")
            },
            Model {
                display_name: "Nome de gemini-2.0-flash".to_owned(),
                context_window: Some(1_048_576),
                max_output_tokens: Some(8_192),
                ..Model::new("gemini-2.0-flash")
            },
        ]
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1beta/models?pageSize=1000");
    assert_eq!(
        requests[1].path,
        "/v1beta/models?pageSize=1000&pageToken=pagina-2"
    );
    for request in &requests {
        assert_eq!(request.header("x-goog-api-key"), Some("chave-de-teste"));
        assert_eq!(request.header("accept"), Some("application/json"));
    }
}

#[tokio::test]
async fn only_gemini_chat_models_with_a_version_and_both_limits_are_kept() {
    let mut only_embeds = listed("gemini-2.5-flash", 1_000, 1_000, true);
    only_embeds["supportedGenerationMethods"] = json!(["embedContent"]);
    let mut no_output_limit = listed("gemini-2.5-flash", 1_000, 1_000, true);
    no_output_limit
        .as_object_mut()
        .unwrap()
        .remove("outputTokenLimit");
    let mut tuned = listed("gemini-2.5-flash", 1_000, 1_000, true);
    tuned["name"] = json!("tunedModels/gemini-2.5-flash");
    let mut unnamed = listed("gemini-3.1-pro-preview", 1_000, 1_000, true);
    unnamed.as_object_mut().unwrap().remove("displayName");

    let models = models_of(vec![
        listed("gemini-2.5-pro", 1_000, 1_000, true),
        listed("gemini-2.5-flash-preview-tts", 1_000, 1_000, false),
        listed("gemini-2.5-flash-image", 1_000, 1_000, false),
        listed("gemini-3.8-flash-live", 1_000, 1_000, true),
        listed("gemini-2.5-computer-use-preview", 1_000, 1_000, true),
        listed("gemini-embedding-001", 1_000, 1_000, false),
        listed("gemini-flash-latest", 1_000, 1_000, true),
        listed("gemini-exp-1206", 1_000, 1_000, true),
        listed("gemini-3", 1_000, 1_000, true),
        listed("gemma-3-27b-it", 1_000, 1_000, false),
        listed("text-embedding-004", 1_000, 1_000, false),
        listed("gemini-2.0-flash", 0, 1_000, false),
        only_embeds,
        no_output_limit,
        tuned,
        unnamed,
    ])
    .await;

    let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
    assert_eq!(ids, ["gemini-2.5-pro", "gemini-3.1-pro-preview"]);
    assert_eq!(models[1].display_name, "gemini-3.1-pro-preview");
}

#[tokio::test]
async fn a_thinking_model_takes_the_levels_of_the_reference_from_its_lowest_one() {
    let models = models_of(vec![
        listed("gemini-2.5-flash", 1_000, 1_000, true),
        listed("gemini-3-flash-preview", 1_000, 1_000, true),
        listed("gemini-3.5-flash-lite", 1_000, 1_000, true),
        listed("gemini-3.1-pro-preview", 1_000, 1_000, true),
        listed("gemini-4-carbon", 1_000, 1_000, true),
    ])
    .await;

    let thinking: Vec<(&str, ThinkingMode, &[Effort])> = models
        .iter()
        .map(|model| (model.id.as_str(), model.thinking, model.efforts.as_slice()))
        .collect();
    let from_minimal = [Effort::Minimal, Effort::Low, Effort::Medium, Effort::High];
    let from_low = [Effort::Low, Effort::Medium, Effort::High];
    assert_eq!(
        thinking,
        [
            ("gemini-2.5-flash", ThinkingMode::Adaptive, &[][..]),
            (
                "gemini-3-flash-preview",
                ThinkingMode::Adaptive,
                &from_minimal[..]
            ),
            (
                "gemini-3.5-flash-lite",
                ThinkingMode::Adaptive,
                &from_minimal[..]
            ),
            (
                "gemini-3.1-pro-preview",
                ThinkingMode::Adaptive,
                &from_low[..]
            ),
            ("gemini-4-carbon", ThinkingMode::Adaptive, &from_low[..]),
        ]
    );
}
