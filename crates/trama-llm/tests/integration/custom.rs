//! Os providers custom: endereço próprio, chave opcional e headers extras com a thread (F17).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::{message_end, message_start, text, text_block};
use common::chat::{MODEL, done, finish, provider, role};
use common::openai::{api_error, completed, created, message_item, message_json, usage_json};
use common::{Recorded, Reply, TestServer, collect, message};
use serde_json::json;
use trama_core::{FailureCategory, Role, StopReason, ThreadId};
use trama_llm::custom::{CustomApi, CustomProvider};
use trama_llm::{CancellationToken, Model, Outcome, Provider, Request, RetryPolicy, StreamEvent};

fn short_answer() -> Reply {
    Reply::sse(role() + &finish("stop") + &done())
}

/// Manda um request ao provider e devolve o que o servidor recebeu.
async fn sent(
    server: &TestServer,
    provider: &CustomProvider,
    thread: Option<ThreadId>,
) -> Recorded {
    server.reply(short_answer());
    let mut request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    request.thread = thread;
    collect(provider.stream(request, CancellationToken::new())).await;
    server.requests().pop().expect("o request não chegou")
}

/// Um provider custom na `api`, no servidor de teste, sem retry.
fn custom(server: &TestServer, api: CustomApi) -> CustomProvider {
    CustomProvider::new("meu-servidor", server.base_url(), api).with_retry(RetryPolicy::never())
}

/// O fim do stream de um request de uma mensagem.
async fn end_of(provider: &CustomProvider, thread: Option<ThreadId>) -> trama_llm::StreamEnd {
    let mut request = Request::new(MODEL, vec![message(Role::User, "oi")], 64);
    request.thread = thread;
    let events = collect(provider.stream(request, CancellationToken::new())).await;
    match events.last() {
        Some(StreamEvent::End(end)) => end.clone(),
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

#[tokio::test]
async fn without_a_key_the_request_goes_without_authorization() {
    let server = TestServer::start().await;

    let request = sent(&server, &provider(&server), None).await;

    assert_eq!(request.header("authorization"), None);
}

#[tokio::test]
async fn with_a_key_the_request_goes_with_a_bearer_token() {
    let server = TestServer::start().await;
    let provider = provider(&server).with_api_key("sk-local");

    let request = sent(&server, &provider, None).await;

    assert_eq!(request.header("authorization"), Some("Bearer sk-local"));
}

#[tokio::test]
async fn the_extra_headers_go_with_the_thread_in_place_of_its_variable() {
    let server = TestServer::start().await;
    let provider = provider(&server)
        .with_header("x-litellm-session-id", "trama-{thread_id}")
        .unwrap()
        .with_header("x-team", "core")
        .unwrap();
    let thread = ThreadId::new();

    let with_thread = sent(&server, &provider, Some(thread)).await;
    let without_thread = sent(&server, &provider, None).await;

    assert_eq!(
        with_thread.header("x-litellm-session-id"),
        Some(format!("trama-{thread}").as_str())
    );
    assert_eq!(with_thread.header("x-team"), Some("core"));
    // Sem thread, o header que pede a thread não vai.
    assert_eq!(without_thread.header("x-litellm-session-id"), None);
    assert_eq!(without_thread.header("x-team"), Some("core"));
}

#[tokio::test]
async fn an_invalid_header_is_refused_when_it_is_added() {
    let custom = || {
        CustomProvider::new("local", "http://localhost:4000", CustomApi::ChatCompletions)
            .with_retry(RetryPolicy::never())
    };

    let bad_name = custom().with_header("x team", "core").unwrap_err();
    let bad_value = custom()
        .with_header("x-team", "linha\nquebrada")
        .unwrap_err();

    assert_eq!(
        bad_name.to_string(),
        "o header `x team` não é válido: o nome tem caracteres que um header não aceita"
    );
    assert_eq!(
        bad_value.to_string(),
        "o header `x-team` não é válido: o valor tem caracteres que um header não aceita"
    );
}

#[tokio::test]
async fn a_custom_provider_on_the_responses_api_answers_through_the_openai_adapter() {
    let server = TestServer::start().await;
    let answer = || {
        Reply::sse(
            created("resp_1")
                + &message_item(0, "msg_1", &["Oi"])
                + &completed(
                    "resp_1",
                    json!([message_json("msg_1", "Oi")]),
                    usage_json(3, 0, 1),
                ),
        )
    };
    server.reply(answer());
    server.reply(answer());
    let without_key = custom(&server, CustomApi::Responses)
        .with_header("x-session-affinity", "{thread_id}")
        .unwrap();
    let with_key = without_key.clone().with_api_key("sk-vllm");
    let thread = ThreadId::new();

    let end = end_of(&without_key, Some(thread)).await;
    end_of(&with_key, None).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(end.content, [text("Oi")]);
    let requests = server.requests();
    assert_eq!(requests[0].path, "/responses");
    assert_eq!(requests[0].header("authorization"), None);
    assert_eq!(
        requests[0].header("x-session-affinity"),
        Some(thread.to_string().as_str())
    );
    assert_eq!(requests[1].header("authorization"), Some("Bearer sk-vllm"));
    assert_eq!(requests[1].header("x-session-affinity"), None);
}

#[tokio::test]
async fn a_custom_provider_on_the_messages_api_answers_through_the_anthropic_adapter() {
    let server = TestServer::start().await;
    let answer = || {
        Reply::sse(
            message_start("msg_1", 3) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
        )
    };
    server.reply(answer());
    server.reply(answer());
    let without_key = custom(&server, CustomApi::Messages)
        .with_header("x-grok-conv-id", "conv-{thread_id}")
        .unwrap();
    let with_key = without_key.clone().with_api_key("sk-litellm");
    let thread = ThreadId::new();

    let end = end_of(&without_key, Some(thread)).await;
    end_of(&with_key, None).await;

    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(end.content, [text("Oi")]);
    let requests = server.requests();
    assert_eq!(requests[0].path, "/v1/messages");
    assert_eq!(requests[0].header("anthropic-version"), Some("2023-06-01"));
    assert_eq!(requests[0].header("x-api-key"), None);
    assert_eq!(
        requests[0].header("x-grok-conv-id"),
        Some(format!("conv-{thread}").as_str())
    );
    assert_eq!(requests[1].header("x-api-key"), Some("sk-litellm"));
    assert_eq!(requests[1].header("x-grok-conv-id"), None);
}

#[tokio::test]
async fn a_not_found_from_a_custom_provider_on_the_responses_api_is_not_repeated() {
    let server = TestServer::start().await;
    server.reply(api_error(
        404,
        Some("invalid_request_error"),
        None,
        "rota desconhecida",
    ));
    server.reply(api_error(
        404,
        Some("invalid_request_error"),
        None,
        "rota desconhecida",
    ));
    // O 404 só repete na OpenAI, como na referência (F03).
    let provider = CustomProvider::new("meu-servidor", server.base_url(), CustomApi::Responses)
        .with_retry(RetryPolicy {
            provider_delay: Duration::from_millis(5),
            provider_max_delay: Duration::from_millis(20),
            network_delay: Duration::from_millis(1),
            jitter: 0.0,
            ..RetryPolicy::default()
        });

    let end = end_of(&provider, None).await;

    let Outcome::Failed(failure) = end.outcome else {
        panic!("o stream não falhou: {end:?}");
    };
    assert_eq!(failure.category, FailureCategory::InvalidRequest);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn the_models_of_a_custom_provider_come_from_its_listing() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({ "object": "list", "data": [
            { "id": "qwen3:8b", "object": "model", "owned_by": "library" },
            { "id": "llama4", "object": "model" }
        ] }),
    ));
    let provider = provider(&server)
        .with_api_key("sk-local")
        .with_header("x-team", "core")
        .unwrap();

    let models = provider.models().await.unwrap();

    assert_eq!(models, [Model::new("qwen3:8b"), Model::new("llama4")]);
    let request = &server.requests()[0];
    assert_eq!(request.method, "GET");
    assert_eq!(request.path, "/models");
    assert_eq!(request.header("authorization"), Some("Bearer sk-local"));
    assert_eq!(request.header("x-team"), Some("core"));
}

#[tokio::test]
async fn the_models_on_the_responses_and_messages_apis_come_from_their_adapters_listing() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        200,
        json!({ "object": "list", "data": [{ "id": "gpt-oss" }] }),
    ));
    server.reply(Reply::json(
        200,
        json!({ "data": [{ "id": "glm-5", "display_name": "GLM 5" }], "has_more": false }),
    ));

    let responses = custom(&server, CustomApi::Responses)
        .models()
        .await
        .unwrap();
    let messages = custom(&server, CustomApi::Messages).models().await.unwrap();

    assert_eq!(responses, [Model::new("gpt-oss")]);
    assert_eq!(
        messages,
        [Model {
            display_name: "GLM 5".to_owned(),
            ..Model::new("glm-5")
        }]
    );
    let paths: Vec<_> = server.requests().into_iter().map(|r| r.path).collect();
    assert_eq!(paths, ["/models", "/v1/models?limit=1000"]);
}
