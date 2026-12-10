//! What Settings › LLM Providers keeps of the model selector in the settings (#228): the
//! "Additional Models" of each provider, which the selector lists beside its catalog, and the
//! models "Models Shown in Picker" hides, which leave the selector but stay in the page's list.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::{Env, TestServer, anthropic};
use serde_json::json;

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
async fn additional_models_join_the_selector_and_hidden_models_leave_it() {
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
        json!({ "model_picker": {
            "custom_models": [
                { "provider_id": "anthropic", "model_id": "claude-opus-5-5-preview" },
                { "provider_id": "anthropic", "model_id": "claude-opus-5-5" },
                { "provider_id": "openrouter", "model_id": "without-a-key" },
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
        ["claude-opus-5-5", "claude-opus-5-5-preview"],
        "the hidden model leaves, the additional one joins once"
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
        [
            "claude-opus-5-5",
            "claude-haiku-4-5",
            "claude-opus-5-5-preview"
        ],
        "the page lists the hidden models too"
    );
    assert!(page.sources.iter().all(|source| !source.agent));
}
