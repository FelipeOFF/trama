//! O cache do prompt no `OpenRouter` (J14, J34): a política do request põe o `cache_control` do
//! tipo `ephemeral` no system e na última mensagem, em partes de conteúdo, e só o `OpenRouter` faz
//! isso entre os serviços da Chat Completions.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::chat::{MODEL, content, done, finish, role};
use common::copilot::{credentials, listed, models, signed_in};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::{Value, json};
use trama_core::{CacheTtl, ContentBlock, FailureCategory, Role};
use trama_llm::{
    CacheMode, CancellationToken, OpenRouter, PromptCache, Provider, Request, RetryPolicy,
};

const fn cache(ttl: CacheTtl) -> PromptCache {
    PromptCache {
        ttl,
        mode: CacheMode::Top,
    }
}

fn answer() -> Reply {
    Reply::sse(role() + &content("Oi") + &finish("stop") + &done())
}

fn openrouter(server: &TestServer) -> OpenRouter {
    OpenRouter::new("sk-or-v1-teste")
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

/// Um request com o system prompt e uma troca de mensagens.
fn conversation(policy: Option<PromptCache>) -> Request {
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia o main"),
            message(Role::Assistant, "Lido."),
            message(Role::User, "E agora o lib"),
        ],
        1024,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.prompt_cache = policy;
    request
}

/// O corpo que o `OpenRouter` do servidor local recebeu para `request`.
async fn sent(request: Request) -> Value {
    let server = TestServer::start().await;
    server.reply(answer());
    collect(openrouter(&server).stream(request, CancellationToken::new())).await;
    server.requests()[0].json()
}

/// O texto numa parte com o marcador.
fn marked(text: &str, marker: &Value) -> Value {
    json!([{ "type": "text", "text": text, "cache_control": marker }])
}

#[tokio::test]
async fn one_hour_marks_the_system_and_the_last_message_in_parts_with_the_ttl_of_one_hour() {
    let body = sent(conversation(Some(cache(CacheTtl::OneHour)))).await;

    let marker = json!({ "type": "ephemeral", "ttl": "1h" });
    let messages = body["messages"].as_array().unwrap();
    assert_eq!(messages[0]["role"], "system");
    assert_eq!(messages[0]["content"], marked("Você é o Trama.", &marker));
    assert_eq!(messages[1]["content"], "Leia o main");
    assert_eq!(messages[2]["content"], "Lido.");
    assert_eq!(messages[3]["content"], marked("E agora o lib", &marker));
    assert_eq!(body.to_string().matches("cache_control").count(), 2);
}

#[tokio::test]
async fn five_minutes_marks_the_same_points_without_the_ttl() {
    let body = sent(conversation(Some(cache(CacheTtl::FiveMinutes)))).await;

    let marker = json!({ "type": "ephemeral" });
    assert_eq!(
        body["messages"][0]["content"],
        marked("Você é o Trama.", &marker)
    );
    assert_eq!(
        body["messages"][3]["content"],
        marked("E agora o lib", &marker)
    );
}

#[tokio::test]
async fn without_a_policy_the_content_goes_as_text_without_a_marker() {
    let body = sent(conversation(None)).await;

    assert!(!body.to_string().contains("cache_control"), "{body}");
    assert_eq!(body["messages"][0]["content"], "Você é o Trama.");
    assert_eq!(body["messages"][3]["content"], "E agora o lib");
}

#[tokio::test]
async fn a_tool_result_at_the_end_takes_the_marker_in_its_own_message() {
    let mut request = conversation(Some(cache(CacheTtl::OneHour)));
    request.messages.push(blocks(
        Role::Assistant,
        vec![ContentBlock::ToolUse {
            id: "call_1".to_owned(),
            name: "read_file".to_owned(),
            input: json!({ "path": "lib.rs" }),
        }],
    ));
    request.messages.push(blocks(
        Role::User,
        vec![ContentBlock::ToolResult {
            tool_use_id: "call_1".to_owned(),
            content: "fn main() {}".to_owned(),
            is_error: false,
        }],
    ));

    let body = sent(request).await;

    let messages = body["messages"].as_array().unwrap();
    let last = messages.last().unwrap();
    assert_eq!(last["role"], "tool");
    assert_eq!(last["tool_call_id"], "call_1");
    assert_eq!(
        last["content"],
        marked("fn main() {}", &json!({ "type": "ephemeral", "ttl": "1h" }))
    );
    assert_eq!(body.to_string().matches("cache_control").count(), 2);
}

#[tokio::test]
async fn a_request_without_a_system_marks_only_the_last_message() {
    let mut request = conversation(Some(cache(CacheTtl::OneHour)));
    request.system = None;

    let body = sent(request).await;

    assert_eq!(body["messages"][0]["content"], "Leia o main");
    assert_eq!(body.to_string().matches("cache_control").count(), 1);
}

#[tokio::test]
async fn a_refused_marker_fails_as_any_other_error_without_a_new_attempt_without_it() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        400,
        json!({ "error": { "message": "cache_control is not supported", "code": 400 } }),
    ));
    server.reply(answer());

    let events = collect(openrouter(&server).stream(
        conversation(Some(cache(CacheTtl::OneHour))),
        CancellationToken::new(),
    ))
    .await;

    let (failure, _) = common::anthropic::failed(&events);
    assert_eq!(failure.category, FailureCategory::InvalidRequest);
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test]
async fn copilot_on_the_chat_completions_sends_the_same_body_with_the_policy() {
    let mut bodies = Vec::new();
    for policy in [None, Some(cache(CacheTtl::OneHour))] {
        let server = TestServer::start().await;
        server.reply(models(vec![listed("gpt-6-mini", &["/chat/completions"])]));
        server.reply(answer());
        let (_dir, credentials) = credentials();
        signed_in(
            &server,
            &credentials,
            "ghu_acesso",
            Duration::from_secs(3600),
        );
        let mut request = conversation(policy);
        "gpt-6-mini".clone_into(&mut request.model);

        let copilot = common::copilot::provider(&server, &credentials);
        collect(copilot.stream(request, CancellationToken::new())).await;

        let chat = server
            .requests()
            .into_iter()
            .find(|request| request.path == "/chat/completions")
            .expect("o Copilot não recebeu o request");
        bodies.push(chat.json());
    }

    assert_eq!(bodies[1], bodies[0]);
    assert!(!bodies[1].to_string().contains("cache_control"));
}
