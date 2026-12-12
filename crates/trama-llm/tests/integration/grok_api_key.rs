//! The Grok source with the xAI key (L181): without a login on the subscription, the turns and the
//! listing go to the xAI public API with `XAI_API_KEY`, from the environment or stored in the
//! credentials; with a login, the subscription wins.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::anthropic::failed;
use common::login::{grok_login, signed_in};
use common::openai::{MODEL, completed, created, message_item, message_json, usage_json};
use common::{MemoryKey, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role};
use trama_llm::credentials::{Credential, Credentials, ProviderId};
use trama_llm::grok::Grok;
use trama_llm::{
    CancellationToken, Effort, Model, Outcome, Provider, Request, RetryPolicy, StreamEvent,
    ThinkingMode,
};

/// The fake servers: the xAI issuer, the Grok proxy of the subscription and the xAI public API.
struct Servers {
    issuer: TestServer,
    proxy: TestServer,
    api: TestServer,
}

impl Servers {
    async fn start() -> Self {
        Self {
            issuer: TestServer::start().await,
            proxy: TestServer::start().await,
            api: TestServer::start().await,
        }
    }

    /// The provider of the login, with both addresses on the test servers and no retry.
    fn grok(&self, credentials: &Arc<Credentials>) -> Grok {
        grok_login(&self.issuer, credentials)
            .provider()
            .with_base_url(self.proxy.base_url())
            .with_api_url(self.api.base_url())
            .with_retry(RetryPolicy::never())
    }
}

/// The credentials in a temporary folder, with `XAI_API_KEY` in the environment when given.
fn credentials(key: Option<&'static str>) -> (tempfile::TempDir, Arc<Credentials>) {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty()).with_env(move |name| {
        (name == "XAI_API_KEY")
            .then(|| key.map(str::to_owned))
            .flatten()
    });
    (dir, Arc::new(credentials))
}

fn short_answer() -> Reply {
    Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Oi"])
            + &completed(
                "resp_1",
                json!([message_json("msg_1", "Oi")]),
                usage_json(3, 0, 1),
            ),
    )
}

async fn outcome(provider: &Grok) -> Outcome {
    let request = Request::new(MODEL, vec![message(Role::User, "oi")], 1024);
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.outcome.clone(),
        other => panic!("the stream did not end: {other:?}"),
    }
}

/// The models of the xAI public API, as `GET /v1/models` lists them.
fn api_listing() -> Reply {
    Reply::json(
        200,
        json!({ "object": "list", "data": [
            {
                "id": "grok-4.7", "object": "model", "owned_by": "xai", "created": 1,
                "aliases": ["grok-latest"], "context_length": 2_000_000,
                "prompt_text_token_price": 20_000, "completion_text_token_price": 80_000,
                "capabilities": {
                    "reasoning_effort": ["low", "medium", "high", "xhigh"],
                    "default_reasoning_effort": "high"
                }
            },
            {
                "id": "grok-4.6-fast-non-reasoning", "object": "model", "context_length": 256_000,
                "completion_text_token_price": 5_000
            },
            // An image model, without a text price.
            {
                "id": "grok-imagine-image", "object": "model", "context_length": 1024,
                "image_price": 200_000_000
            },
            // Without a context window the Trama cannot fit a turn.
            { "id": "grok-4.5", "object": "model", "completion_text_token_price": 1 }
        ] }),
    )
}

#[tokio::test]
async fn with_only_the_key_in_the_environment_the_turn_goes_to_the_xai_api() {
    let servers = Servers::start().await;
    servers.api.reply(short_answer());
    let (_dir, credentials) = credentials(Some("xai-test-key"));

    let ended = outcome(&servers.grok(&credentials)).await;

    assert!(matches!(ended, Outcome::Completed { .. }), "{ended:?}");
    assert!(servers.proxy.requests().is_empty());
    assert!(servers.issuer.requests().is_empty());
    let turn = &servers.api.requests()[0];
    assert_eq!(
        (turn.method.as_str(), turn.path.as_str()),
        ("POST", "/responses")
    );
    assert_eq!(turn.header("authorization"), Some("Bearer xai-test-key"));
    assert_eq!(turn.header("x-xai-token-auth"), None, "not the CLI's token");
    assert_eq!(turn.json()["model"], json!(MODEL));
}

#[tokio::test]
async fn an_unreadable_login_does_not_send_the_turn_to_the_paid_api() {
    let servers = Servers::start().await;
    let (_dir, credentials) = credentials(Some("xai-test-key"));
    signed_in(&credentials, &ProviderId::Grok, "at-grok", 3600, None);
    std::fs::write(credentials.path(), "corrupted login file").unwrap();

    let ended = outcome(&servers.grok(&credentials)).await;

    assert!(
        matches!(ended, Outcome::Failed(failure) if failure.category == FailureCategory::Authentication)
    );
    assert!(servers.api.requests().is_empty());
}

#[tokio::test]
async fn the_xai_api_key_is_redacted_from_errors_returned_by_the_api() {
    let servers = Servers::start().await;
    let (_dir, credentials) = credentials(Some("xai-test-key"));
    let reply = || {
        Reply::json(
            401,
            json!({ "error": { "message": "rejected xai-test-key" } }),
        )
    };
    servers.api.reply(reply());
    servers.api.reply(reply());
    let provider = servers.grok(&credentials);

    let listing = provider.models().await.unwrap_err();
    let Outcome::Failed(turn) = outcome(&provider).await else {
        panic!("the request should have failed");
    };

    assert_eq!(listing.message, "rejected [redacted]");
    assert_eq!(turn.message, "rejected [redacted]");
}

#[tokio::test]
async fn with_only_a_stored_key_the_models_come_from_the_xai_api_listing() {
    let servers = Servers::start().await;
    servers.api.reply(api_listing());
    let (_dir, credentials) = credentials(None);
    credentials
        .set(&ProviderId::XAi, Credential::api_key("xai-stored-key"))
        .unwrap();

    let models = servers.grok(&credentials).models().await;

    assert_eq!(
        models,
        Ok(vec![
            Model {
                context_window: Some(2_000_000),
                thinking: ThinkingMode::Adaptive,
                efforts: vec![Effort::Low, Effort::Medium, Effort::High, Effort::XHigh],
                default_effort: Some(Effort::High),
                ..Model::new("grok-4.7")
            },
            Model {
                context_window: Some(256_000),
                ..Model::new("grok-4.6-fast-non-reasoning")
            },
        ])
    );
    let listing = &servers.api.requests()[0];
    assert_eq!(
        (listing.method.as_str(), listing.path.as_str()),
        ("GET", "/models")
    );
    assert_eq!(
        listing.header("authorization"),
        Some("Bearer xai-stored-key")
    );
    assert!(servers.proxy.requests().is_empty());
}

#[tokio::test]
async fn with_the_login_and_the_key_the_subscription_wins() {
    let servers = Servers::start().await;
    servers.proxy.reply(short_answer());
    let (_dir, credentials) = credentials(Some("xai-test-key"));
    signed_in(&credentials, &ProviderId::Grok, "at-grok", 3600, None);

    let ended = outcome(&servers.grok(&credentials)).await;

    assert!(matches!(ended, Outcome::Completed { .. }), "{ended:?}");
    assert!(servers.api.requests().is_empty());
    let turn = &servers.proxy.requests()[0];
    assert_eq!(turn.header("authorization"), Some("Bearer at-grok"));
    assert_eq!(turn.header("x-xai-token-auth"), Some("xai-grok-cli"));
}

#[tokio::test]
async fn without_the_login_and_the_key_the_turn_asks_for_the_login() {
    let servers = Servers::start().await;
    let (_dir, credentials) = credentials(None);

    let events = collect(servers.grok(&credentials).stream(
        Request::new(MODEL, vec![message(Role::User, "oi")], 1024),
        CancellationToken::new(),
    ))
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Authentication);
    assert_eq!(failure.message, "nenhum login do Grok: entre com a conta");
    assert!(servers.proxy.requests().is_empty());
    assert!(servers.api.requests().is_empty());
}

#[tokio::test]
async fn a_key_listing_without_a_text_model_fails_as_permission_denied() {
    let servers = Servers::start().await;
    servers.api.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "grok-imagine-image", "context_length": 1024, "image_price": 1 }] }),
    ));
    let (_dir, credentials) = credentials(Some("xai-test-key"));

    let failure = servers.grok(&credentials).models().await.unwrap_err();

    assert_eq!(failure.category, FailureCategory::PermissionDenied);
}
