//! A listagem de modelos da OpenAI (F24).

mod common;

use common::openai::{api_error, provider};
use common::{Reply, TestServer};
use serde_json::json;
use trama_core::FailureCategory;
use trama_llm::{Failure, Model, Provider};

#[tokio::test]
async fn the_models_come_from_the_listing_with_the_key() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({
            "object": "list",
            "data": [
                { "id": "gpt-6-astra", "object": "model", "created": 1_780_000_000, "owned_by": "openai" },
                { "id": "gpt-6-luna", "object": "model", "created": 1_780_000_001, "owned_by": "system" }
            ]
        }),
    ));

    let models = provider(&server).models().await;

    assert_eq!(
        models,
        Ok(vec![Model::new("gpt-6-astra"), Model::new("gpt-6-luna")])
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/models");
    assert_eq!(
        requests[0].header("authorization"),
        Some("Bearer chave-de-teste")
    );
}

#[tokio::test]
async fn a_failed_listing_is_classified_like_the_stream() {
    let server = TestServer::start().await;
    server.reply(api_error(
        401,
        Some("authentication_error"),
        Some("invalid_api_key"),
        "Incorrect API key provided",
    ));

    let models = provider(&server).models().await;

    assert_eq!(
        models,
        Err(Failure::new(
            FailureCategory::Authentication,
            Some(401),
            "Incorrect API key provided"
        ))
    );
}

#[tokio::test]
async fn an_unreadable_listing_is_an_internal_failure() {
    let server = TestServer::start().await;
    server.reply(Reply::json(200, json!({ "data": "nada" })));

    let models = provider(&server).models().await;

    assert_eq!(
        models.map_err(|failure| failure.category),
        Err(FailureCategory::Internal)
    );
}
