//! The keys of the built-in providers that Settings › LLM Providers puts, changes and removes
//! (#228): they go to the instance's encrypted credentials, never to the settings files, the
//! model selector's catalog follows at once, and the page can take a key from the provider's
//! environment variable or from the `OpenCode` CLI's login.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};

use common::{Env, MemoryKey, Piece, Reply, TestServer};
use serde_json::json;
use tokio::sync::broadcast::Receiver;
use trama_core::{FailureCategory, ThreadId};
use trama_llm::Provider;
use trama_llm::credentials::{CipherKey, Credentials, KeyError, KeySource, ProviderId};
use trama_llm::custom::{CustomApi, CustomProvider, Preset};
use trama_runtime::auth::Found;
use trama_runtime::{InstanceEvent, ProviderKey};

#[derive(Debug)]
struct HoldKeyWrite {
    file: PathBuf,
    endpoint: String,
    entered: tokio::sync::oneshot::Sender<()>,
    resume: mpsc::Receiver<Result<(), KeyError>>,
}

#[derive(Debug, Clone, Default)]
struct RotationKeys {
    key: MemoryKey,
    hold: Arc<Mutex<Option<HoldKeyWrite>>>,
}

impl KeySource for RotationKeys {
    fn load(&self) -> Result<Option<CipherKey>, KeyError> {
        let hold = {
            let mut pending = self.hold.lock().unwrap();
            let changed = pending.as_ref().is_some_and(|hold| {
                fs::read_to_string(&hold.file).is_ok_and(|text| text.contains(&hold.endpoint))
            });
            let hold = if changed { pending.take() } else { None };
            drop(pending);
            hold
        };
        if let Some(hold) = hold {
            hold.entered.send(()).unwrap();
            hold.resume.recv_timeout(common::PATIENCE).unwrap()?;
        }
        self.key.load()
    }

    fn store(&self, key: &CipherKey) -> Result<(), KeyError> {
        self.key.store(key)
    }
}

struct Rotation {
    env: Env,
    keys: RotationKeys,
    old: CustomProvider,
    new: CustomProvider,
    new_url: String,
}

impl Rotation {
    async fn start(server: &TestServer) -> Self {
        let keys = RotationKeys::default();
        let env = Env::without_provider(|options| options.with_key_source(keys.clone())).await;
        let credentials = Arc::new(
            Credentials::new(env.instance(), keys.clone())
                .with_env(|name| (name == "LITELLM_API_KEY").then(|| "sk-old-endpoint".to_owned())),
        );
        let old_url = format!("{}/old", server.base_url());
        let new_url = format!("{}/new", server.base_url());
        let client = |url: &str| {
            CustomProvider::from_preset("gateway", Preset::LiteLlm)
                .with_base_url(url)
                .with_credentials(credentials.clone())
        };
        let (old, new) = (client(&old_url), client(&new_url));
        fs::write(
            env.runtime.instance().settings(),
            json!({ "providers": {
            "gateway": { "api": "chat_completions", "base_url": old_url }
        } })
            .to_string(),
        )
        .unwrap();
        env.runtime
            .set_provider_key(&ProviderId::Custom("gateway".to_owned()), "sk-old-stored")
            .await
            .unwrap();
        server.always(
            "GET",
            "/old/models",
            Reply::json(200, json!({"data":[{"id":"model"}]})),
        );
        server.always(
            "GET",
            "/new/models",
            Reply::json(200, json!({"data":[{"id":"model"}]})),
        );
        old.models().await.unwrap();
        Self {
            env,
            keys,
            old,
            new,
            new_url,
        }
    }

    async fn save(&self, result: Result<(), KeyError>) -> Result<(), String> {
        let (entered, blocked) = tokio::sync::oneshot::channel();
        let (resume, release) = mpsc::channel();
        *self.keys.hold.lock().unwrap() = Some(HoldKeyWrite {
            file: self.env.runtime.instance().settings(),
            endpoint: self.new_url.clone(),
            entered,
            resume: release,
        });
        let runtime = self.env.runtime.clone();
        let section =
            serde_json::from_value(json!({ "api": "chat_completions", "base_url": self.new_url }))
                .unwrap();
        let save = tokio::spawn(async move {
            runtime
                .save_custom_provider(
                    "gateway".to_owned(),
                    section,
                    Some("sk-new-endpoint".to_owned()),
                )
                .await
        });
        tokio::time::timeout(common::PATIENCE, blocked)
            .await
            .unwrap()
            .unwrap();
        let during = tokio::join!(self.old.models(), self.new.models());
        resume.send(result).unwrap();
        let saved = save.await.unwrap();
        assert_missing_key(during.0);
        assert_missing_key(during.1);
        saved
    }
}

fn assert_missing_key(result: Result<Vec<trama_llm::Model>, trama_llm::Failure>) {
    let error = result.unwrap_err();
    assert_eq!(error.category, FailureCategory::Authentication);
    assert!(error.message.contains("nenhuma chave de API"), "{error:?}");
}

fn received_by_endpoint(server: &TestServer) -> Vec<(String, Option<String>)> {
    server
        .fixed_requests()
        .into_iter()
        .map(|request| {
            (
                request.path.clone(),
                request.header("authorization").map(str::to_owned),
            )
        })
        .collect()
}

#[tokio::test]
async fn an_open_custom_client_never_sends_the_key_for_the_other_url() {
    let server = TestServer::start().await;
    let rotation = Rotation::start(&server).await;
    rotation.save(Ok(())).await.unwrap();
    assert_missing_key(rotation.old.models().await);
    rotation.new.models().await.unwrap();
    assert_eq!(
        received_by_endpoint(&server),
        [
            (
                "/old/models".to_owned(),
                Some("Bearer sk-old-endpoint".to_owned())
            ),
            (
                "/new/models".to_owned(),
                Some("Bearer sk-new-endpoint".to_owned())
            ),
        ]
    );
}

#[tokio::test]
async fn a_failed_key_write_leaves_the_new_custom_url_without_a_key() {
    let server = TestServer::start().await;
    let rotation = Rotation::start(&server).await;
    let error = rotation
        .save(Err(KeyError::new("fixture refused the new key")))
        .await
        .unwrap_err();
    assert!(error.contains("fixture refused the new key"));
    assert!(instance_text(&rotation.env).contains(&rotation.new_url));
    assert_eq!(
        rotation.env.runtime.missing_custom_keys().await,
        ["gateway"]
    );
    assert_missing_key(rotation.new.models().await);
    assert_eq!(
        received_by_endpoint(&server),
        [(
            "/old/models".to_owned(),
            Some("Bearer sk-old-endpoint".to_owned())
        ),]
    );
}

#[tokio::test]
async fn a_workspace_url_cannot_use_the_instance_custom_key() {
    let server = TestServer::start().await;
    let rotation = Rotation::start(&server).await;
    let runtime = &rotation.env.runtime;
    let opened = runtime
        .open_workspace(rotation.env.project())
        .await
        .unwrap();
    let thread = runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap();
    let dir = rotation.env.project().join(".trama");
    fs::create_dir_all(&dir).unwrap();
    let override_url = format!("{}/override", server.base_url());
    fs::write(
        dir.join("settings.json"),
        json!({ "providers": {
        "gateway": { "base_url": override_url }
    } })
        .to_string(),
    )
    .unwrap();
    server.always(
        "GET",
        "/override/models",
        Reply::json(200, json!({"data":[{"id":"model"}]})),
    );

    for _ in 0..2 {
        let catalog = runtime.model_catalog(thread.id).await.unwrap();
        let source = catalog
            .sources
            .iter()
            .find(|source| source.id == "gateway")
            .unwrap();
        assert!(
            source
                .failure
                .as_deref()
                .unwrap()
                .contains("authentication")
        );
        assert_eq!(
            received_by_endpoint(&server),
            [(
                "/old/models".to_owned(),
                Some("Bearer sk-old-endpoint".to_owned())
            ),]
        );
        let section = serde_json::from_value(json!({
            "api": "chat_completions", "base_url": rotation.new_url
        }))
        .unwrap();
        runtime
            .save_custom_provider(
                "gateway".to_owned(),
                section,
                Some("sk-new-endpoint".to_owned()),
            )
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn a_custom_messages_catalog_rechecks_the_key_between_pages() {
    let server = TestServer::start().await;
    let rotation = Rotation::start(&server).await;
    let provider = CustomProvider::new(
        "gateway",
        format!("{}/old", server.base_url()),
        CustomApi::Messages,
    )
    .with_credentials(Arc::new(Credentials::new(
        rotation.env.instance(),
        rotation.keys.clone(),
    )));
    let release = Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::json(
            200,
            json!({
                "data": [], "has_more": true, "last_id": "first"
            }),
        )
        .then(Piece::Wait(release.clone())),
    );
    server.reply(Reply::json(200, json!({"data": [], "has_more": false})));
    let read = tokio::spawn(async move { provider.models().await });
    common::wait_until("the first Messages catalog request", async || {
        server.requests().first().cloned()
    })
    .await;
    rotation.save(Ok(())).await.unwrap();
    release.notify_one();

    assert_missing_key(read.await.unwrap());
    let seen = server.requests();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].header("x-api-key"), Some("sk-old-stored"));
}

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
