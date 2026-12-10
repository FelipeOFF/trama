//! The keys of the built-in providers that Settings › LLM Providers puts, changes and removes
//! (#228): they go to the instance's encrypted credentials, never to the settings files, the
//! model selector's catalog follows at once, and the page can take a key from the provider's
//! environment variable or from the `OpenCode` CLI's login.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;

use common::{Env, TestServer};
use serde_json::json;
use tokio::sync::broadcast::Receiver;
use trama_core::ThreadId;
use trama_llm::credentials::ProviderId;
use trama_runtime::auth::Found;
use trama_runtime::{InstanceEvent, ProviderKey};

/// A runtime with Anthropic on the fake server, without a key in the environment.
async fn without_key(server: &TestServer, extra: &'static [(&'static str, &'static str)]) -> Env {
    let base_url = server.base_url();
    Env::with(server, |options| {
        options.with_env(common::without_agent(move |name| {
            if name == "ANTHROPIC_BASE_URL" {
                return Some(base_url.clone());
            }
            extra
                .iter()
                .find(|(variable, _)| *variable == name)
                .map(|(_, value)| (*value).to_owned())
        }))
    })
    .await
}

async fn thread(env: &Env) -> ThreadId {
    env.runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id
}

async fn sources(env: &Env, thread: ThreadId) -> Vec<String> {
    env.runtime
        .model_catalog(thread)
        .await
        .unwrap()
        .sources
        .into_iter()
        .map(|source| source.id)
        .collect()
}

async fn key(env: &Env, provider: &ProviderId) -> ProviderKey {
    env.runtime.provider_key(provider).await
}

/// Waits for the event that tells the providers changed.
async fn changed(events: &mut Receiver<InstanceEvent>) {
    tokio::time::timeout(common::PATIENCE, async {
        loop {
            if events.recv().await.unwrap() == InstanceEvent::ProvidersChanged {
                return;
            }
        }
    })
    .await
    .expect("the runtime told the providers changed");
}

/// What the instance's files hold as text, to look for a key that must not be there.
fn instance_text(env: &Env) -> String {
    let settings = env.runtime.instance().settings();
    fs::read_to_string(settings).unwrap_or_default()
}

fn listing_keys(server: &TestServer) -> Vec<String> {
    server
        .fixed_requests()
        .iter()
        .filter(|request| request.path.starts_with("/v1/models"))
        .filter_map(|request| request.header("x-api-key").map(str::to_owned))
        .collect()
}

#[tokio::test]
async fn a_key_put_changed_and_removed_changes_the_selector_at_once() {
    let server = TestServer::start().await;
    let env = without_key(&server, &[]).await;
    let thread = thread(&env).await;
    assert!(
        !sources(&env, thread)
            .await
            .contains(&"anthropic".to_owned())
    );
    assert_eq!(key(&env, &ProviderId::Anthropic).await.found, Ok(None));
    let mut events = env.runtime.subscribe();

    env.runtime
        .set_provider_key(&ProviderId::Anthropic, "  sk-ant-first \n")
        .await
        .unwrap();
    changed(&mut events).await;
    assert!(
        sources(&env, thread)
            .await
            .contains(&"anthropic".to_owned())
    );
    assert_eq!(
        key(&env, &ProviderId::Anthropic).await.found,
        Ok(Some(Found::StoredKey))
    );
    assert!(key(&env, &ProviderId::Anthropic).await.stored);
    assert_eq!(listing_keys(&server).last().unwrap(), "sk-ant-first");

    env.runtime
        .set_provider_key(&ProviderId::Anthropic, "sk-ant-second")
        .await
        .unwrap();
    changed(&mut events).await;
    sources(&env, thread).await;
    assert_eq!(listing_keys(&server).last().unwrap(), "sk-ant-second");

    assert!(
        env.runtime
            .reset_provider_key(&ProviderId::Anthropic)
            .await
            .unwrap()
    );
    changed(&mut events).await;
    assert!(
        !sources(&env, thread)
            .await
            .contains(&"anthropic".to_owned())
    );
    assert_eq!(key(&env, &ProviderId::Anthropic).await.found, Ok(None));
    assert!(
        !env.runtime
            .reset_provider_key(&ProviderId::Anthropic)
            .await
            .unwrap(),
        "nothing left to remove"
    );
    assert!(!instance_text(&env).contains("sk-ant"));
}

#[tokio::test]
async fn a_catalog_error_does_not_expose_the_key_echoed_by_the_provider() {
    let server = TestServer::start().await;
    let env = without_key(&server, &[]).await;
    let key = "sk-ant-catalog-fixture";
    server.always(
        "GET",
        "/v1/models",
        common::Reply::text(401, &format!("Invalid API key: {key}")),
    );
    env.runtime
        .set_provider_key(&ProviderId::Anthropic, key)
        .await
        .unwrap();

    let catalog = env.runtime.provider_catalog().await.unwrap();
    let source = catalog
        .sources
        .iter()
        .find(|source| source.id == "anthropic")
        .unwrap();
    let failure = source
        .failure
        .as_deref()
        .expect("the provider rejected the key");
    assert!(!failure.contains(key));
    assert!(failure.contains("401"));
    assert!(!format!("{catalog:?}").contains(key));
}

#[tokio::test]
async fn an_empty_key_is_refused_and_keeps_the_stored_one() {
    let server = TestServer::start().await;
    let env = without_key(&server, &[]).await;
    env.runtime
        .set_provider_key(&ProviderId::OpenRouter, "sk-or-kept")
        .await
        .unwrap();

    assert!(
        env.runtime
            .set_provider_key(&ProviderId::OpenRouter, "   ")
            .await
            .is_err()
    );
    assert_eq!(
        key(&env, &ProviderId::OpenRouter).await.found,
        Ok(Some(Found::StoredKey))
    );
}

#[tokio::test]
async fn the_key_of_the_environment_variable_is_kept_as_the_stored_key() {
    let server = TestServer::start().await;
    let env = without_key(&server, &[("OPENROUTER_API_KEY", "sk-or-from-env")]).await;
    let before = key(&env, &ProviderId::OpenRouter).await;
    assert_eq!(before.env_var, Some("OPENROUTER_API_KEY"));
    assert_eq!(
        before.found,
        Ok(Some(Found::Environment("OPENROUTER_API_KEY")))
    );
    assert_eq!(
        key(&env, &ProviderId::OpenCodeZen).await.env_var,
        None,
        "OpenCode Zen has no variable"
    );
    let mut events = env.runtime.subscribe();

    assert_eq!(
        env.runtime
            .paste_env_key(&ProviderId::OpenRouter)
            .await
            .unwrap(),
        Some("OPENROUTER_API_KEY")
    );
    changed(&mut events).await;
    assert!(key(&env, &ProviderId::OpenRouter).await.stored);

    let stored = trama_llm::credentials::Credentials::new(env.instance(), env.keys.clone())
        .get(&ProviderId::OpenRouter)
        .unwrap();
    assert_eq!(
        stored,
        Some(trama_llm::credentials::Credential::api_key(
            "sk-or-from-env"
        ))
    );
    assert_eq!(
        env.runtime
            .paste_env_key(&ProviderId::Anthropic)
            .await
            .unwrap(),
        None,
        "no variable to paste from"
    );
    assert!(!instance_text(&env).contains("sk-or"));
}

#[tokio::test]
async fn the_key_of_the_opencode_login_is_imported_when_there_is_one() {
    let server = TestServer::start().await;
    let env = without_key(&server, &[]).await;
    let file = env.home().join(".local/share/opencode/auth.json");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(
        &file,
        json!({
            "opencode-go": { "type": "api", "key": "sk-go-opencode" },
            "openrouter": { "type": "api", "key": "sk-or-not-imported" },
            "github-copilot": { "type": "oauth", "refresh": "not-a-key" },
        })
        .to_string(),
    )
    .unwrap();
    assert!(key(&env, &ProviderId::OpenCodeGo).await.opencode);
    assert!(!key(&env, &ProviderId::OpenCodeZen).await.opencode);
    assert!(
        !key(&env, &ProviderId::OpenRouter).await.opencode,
        "only the OpenCode keys, as the reference"
    );

    assert!(
        env.runtime
            .import_opencode_key(&ProviderId::OpenCodeGo)
            .await
            .unwrap()
    );
    assert!(
        !env.runtime
            .import_opencode_key(&ProviderId::OpenRouter)
            .await
            .unwrap()
    );

    let stored = trama_llm::credentials::Credentials::new(env.instance(), env.keys.clone())
        .get(&ProviderId::OpenCodeGo)
        .unwrap();
    assert_eq!(
        stored,
        Some(trama_llm::credentials::Credential::api_key(
            "sk-go-opencode"
        ))
    );
    assert!(key(&env, &ProviderId::OpenCodeGo).await.stored);
}
