//! What Settings › LLM Providers keeps of the model selector in the settings (#228): the
//! catalog-backed `OpenRouter` IDs and the models that remain in the page while hidden in the picker.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::{Env, Reply, TestServer, anthropic};
use serde_json::json;
use trama_llm::credentials::ProviderId;

fn models_of(catalog: &trama_runtime::ModelCatalog, source: &str) -> Vec<String> {
    catalog
        .sources
        .iter()
        .find(|listed| listed.id == source)
        .map(|listed| {
            listed
                .models
                .iter()
                .map(|model| model.spec.model.clone())
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
async fn the_picker_ignores_additional_models_outside_the_openrouter_catalog() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        anthropic::listing(vec![
            anthropic::listed("claude-opus-5-5", 32_000),
            anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
    fs::write(
        env.runtime.instance().settings(),
        json!({ "providers": { "openrouter": { "base_url": format!("{}/openrouter", server.base_url()) } },
          "model_picker": {
            "custom_models": [
                { "provider_id": "anthropic", "model_id": "claude-opus-5-5-preview" },
                { "provider_id": "anthropic", "model_id": "claude-opus-5-5" },
                { "provider_id": "openrouter", "model_id": "unknown/model" },
                { "provider_id": "openrouter", "model_id": "known/model" },
            ],
            "hidden_models": [{ "provider_id": "anthropic", "model_id": "claude-haiku-4-5" }],
        } })
        .to_string(),
    )
    .unwrap();
    let thread = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;

    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(
        models_of(&catalog, "anthropic"),
        ["claude-opus-5-5"],
        "the hidden model leaves and the legacy additional model is ignored"
    );
    assert!(
        !catalog
            .sources
            .iter()
            .any(|source| source.id == "openrouter"),
        "an additional model does not make a source of a provider without a key"
    );

    let page = env.runtime.provider_catalog().await.unwrap();
    assert_eq!(
        models_of(&page, "anthropic"),
        ["claude-opus-5-5", "claude-haiku-4-5"],
        "the page lists the hidden models too"
    );
    assert!(page.sources.iter().all(|source| !source.agent));

    server.always(
        "GET",
        "/openrouter/models",
        Reply::json(
            200,
            json!({
                "data": [{"id": "known/model", "name": "Known Model", "context_length": 120_000}]
            }),
        ),
    );
    env.runtime
        .set_provider_key(&ProviderId::OpenRouter, "sk-test-openrouter")
        .await
        .unwrap();
    let catalog = env.runtime.model_catalog(thread).await.unwrap();
    assert_eq!(models_of(&catalog, "openrouter"), ["known/model"]);
    let listed = catalog
        .sources
        .iter()
        .find(|source| source.id == "openrouter")
        .unwrap();
    assert_eq!(listed.models[0].name, "Known Model");
    assert_eq!(listed.models[0].context_window, Some(120_000));
}
