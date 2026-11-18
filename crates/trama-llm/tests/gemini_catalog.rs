//! O catálogo de modelos do Gemini, pela listagem da API, contra o servidor local de teste.

mod common;

use common::gemini::provider;
use common::{Reply, TestServer};
use serde_json::{Value, json};
use trama_llm::{Model, Provider};

/// Um modelo como a listagem o descreve.
fn listed(id: &str, display_name: &str, input: u64, output: u32) -> Value {
    json!({
        "name": format!("models/{id}"),
        "baseModelId": id,
        "version": "001",
        "displayName": display_name,
        "description": "Um modelo.",
        "inputTokenLimit": input,
        "outputTokenLimit": output,
        "supportedGenerationMethods": ["generateContent", "countTokens"],
    })
}

#[tokio::test]
async fn the_models_come_from_every_page_of_the_listing_with_the_key() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({
            "models": [listed("gemini-3.8-flash", "Gemini 3.8 Flash", 1_048_576, 65_536)],
            "nextPageToken": "pagina-2",
        }),
    ));
    server.reply(Reply::json(
        200,
        json!({ "models": [listed("gemini-4-carbon", "Gemini 4 Carbon", 2_097_152, 131_072)] }),
    ));

    let models = provider(&server).models().await.unwrap();

    let model = |id: &str, display_name: &str, input: u64, output: u32| Model {
        display_name: display_name.to_owned(),
        context_window: Some(input),
        max_output_tokens: Some(output),
        ..Model::new(id)
    };
    assert_eq!(
        models[..],
        [
            model("gemini-3.8-flash", "Gemini 3.8 Flash", 1_048_576, 65_536),
            model("gemini-4-carbon", "Gemini 4 Carbon", 2_097_152, 131_072),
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
    }
}
