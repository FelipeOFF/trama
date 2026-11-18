//! Os presets dos providers custom, o reconhecimento pelo endereço e a chave resolvida nas
//! credenciais: a variável do preset, a guardada ou nenhuma (F17, F19).

mod common;

use std::sync::Arc;

use common::chat::{MODEL, done, finish, role};
use common::{MemoryKey, Reply, TestServer, collect, message};
use trama_core::Role;
use trama_llm::credentials::{Credential, Credentials, ProviderId};
use trama_llm::custom::{CustomApi, CustomProvider, Preset};
use trama_llm::{CancellationToken, Provider, Request, RetryPolicy};

#[test]
fn each_preset_has_its_address_and_the_environment_variable_of_its_key() {
    let presets: Vec<_> = Preset::ALL
        .iter()
        .map(|preset| {
            (
                preset.name(),
                preset.base_url(),
                preset.env_var(),
                preset.api(),
            )
        })
        .collect();

    let chat = CustomApi::ChatCompletions;
    assert_eq!(
        presets,
        [
            (
                "Ollama",
                "http://localhost:11434/v1",
                "OLLAMA_API_KEY",
                chat
            ),
            (
                "LM Studio",
                "http://localhost:1234/v1",
                "LM_API_TOKEN",
                chat
            ),
            ("LiteLLM", "http://localhost:4000", "LITELLM_API_KEY", chat),
            (
                "DeepSeek",
                "https://api.deepseek.com/v1",
                "DEEPSEEK_API_KEY",
                chat
            ),
            (
                "Mistral",
                "https://api.mistral.ai/v1",
                "MISTRAL_API_KEY",
                chat
            ),
            ("z.ai", "https://api.z.ai/api/paas/v4", "ZAI_API_KEY", chat),
            ("xAI", "https://api.x.ai/v1", "XAI_API_KEY", chat),
            (
                "Baseten",
                "https://inference.baseten.co/v1",
                "BASETEN_API_KEY",
                chat
            ),
        ]
    );
}

#[test]
fn a_known_address_is_recognized_as_its_preset() {
    let table = [
        ("http://localhost:11434/v1", Some(Preset::Ollama)),
        ("https://ollama.com/v1", Some(Preset::Ollama)),
        ("http://127.0.0.1:1234/v1", Some(Preset::LmStudio)),
        ("http://localhost:4000/v1", Some(Preset::LiteLlm)),
        ("https://api.deepseek.com", Some(Preset::DeepSeek)),
        ("https://api.mistral.ai/v1", Some(Preset::Mistral)),
        ("https://api.z.ai/api/anthropic", Some(Preset::ZAi)),
        ("https://api.x.ai/v1", Some(Preset::XAi)),
        ("https://inference.baseten.co/v1", Some(Preset::Baseten)),
        ("http://localhost:8080/v1", None),
        ("https://proxy.example.com/v1", None),
        ("ftp://api.x.ai/v1", None),
        ("api.x.ai/v1", None),
    ];
    for (url, expected) in table {
        assert_eq!(Preset::from_url(url), expected, "{url}");
    }
}

fn answer() -> Reply {
    Reply::sse(role() + &finish("stop") + &done())
}

/// A credencial que o servidor recebeu no request do provider.
async fn authorization(server: &TestServer, provider: &CustomProvider) -> Option<String> {
    server.reply(answer());
    let request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    collect(provider.stream(request, CancellationToken::new())).await;
    let recorded = server.requests().pop().expect("o request não chegou");
    recorded.header("authorization").map(str::to_owned)
}

fn deepseek(server: &TestServer, credentials: Credentials) -> CustomProvider {
    CustomProvider::from_preset("deepseek", Preset::DeepSeek)
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
        .with_credentials(Arc::new(credentials))
}

#[tokio::test]
async fn the_variable_of_the_preset_goes_ahead_of_the_stored_key() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "DEEPSEEK_API_KEY").then(|| "sk-do-ambiente".to_owned()));
    let id = ProviderId::Custom("deepseek".to_owned());
    credentials
        .set(&id, Credential::api_key("sk-guardada"))
        .unwrap();

    let sent = authorization(&server, &deepseek(&server, credentials)).await;

    assert_eq!(sent.as_deref(), Some("Bearer sk-do-ambiente"));
}

#[tokio::test]
async fn without_the_variable_the_stored_key_of_the_custom_provider_goes() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "OPENAI_API_KEY").then(|| "sk-de-outro".to_owned()));
    credentials
        .set(
            &ProviderId::Custom("deepseek".to_owned()),
            Credential::api_key("sk-guardada"),
        )
        .unwrap();

    let sent = authorization(&server, &deepseek(&server, credentials)).await;

    assert_eq!(sent.as_deref(), Some("Bearer sk-guardada"));
}

#[tokio::test]
async fn without_any_key_the_custom_provider_goes_without_authorization() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());

    let sent = authorization(&server, &deepseek(&server, credentials)).await;

    assert_eq!(sent, None);
}

#[tokio::test]
async fn a_custom_provider_at_a_known_address_reads_the_variable_of_that_preset() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty())
        .with_env(|name| (name == "XAI_API_KEY").then(|| "xai-do-ambiente".to_owned()));
    let provider = CustomProvider::new(
        "grok-por-chave",
        "https://api.x.ai/v1",
        CustomApi::ChatCompletions,
    )
    .with_base_url(server.base_url())
    .with_retry(RetryPolicy::never())
    .with_credentials(Arc::new(credentials));

    let sent = authorization(&server, &provider).await;

    assert_eq!(sent.as_deref(), Some("Bearer xai-do-ambiente"));
}
