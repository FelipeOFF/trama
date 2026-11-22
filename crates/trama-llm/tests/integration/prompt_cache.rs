//! O cache do prompt na família Messages (J13, J34): a política do request põe o `cache_control`
//! no corpo que o provider recebe, e o request sem política sai sem marcador.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{MODEL, api_error, failed, message_end, message_start, provider};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::{Value, json};
use trama_core::{CacheTtl, ContentBlock, FailureCategory, Reasoning, Role};
use trama_llm::{
    CacheMode, CancellationToken, Intent, PromptCache, Provider, Request, ToolDefinition,
};

fn tool(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.to_owned(),
        description: format!("A tool {name}."),
        input_schema: json!({ "type": "object", "properties": {} }),
    }
}

/// Um request com o system prompt, uma mensagem de sistema, duas tools e uma troca de mensagens.
fn conversation(cache: Option<PromptCache>) -> Request {
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia o main"),
            message(Role::System, "Aviso do runtime."),
            message(Role::Assistant, "Lido."),
            message(Role::User, "E agora o lib"),
        ],
        1024,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.tools = vec![tool("read_file"), tool("terminal")];
    request.prompt_cache = cache;
    request
}

/// O corpo que a Anthropic do servidor local recebeu para `request`.
async fn sent(request: Request) -> Value {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &message_end("end_turn", 1),
    ));
    collect(provider(&server).stream(request, CancellationToken::new())).await;
    server.requests()[0].json()
}

const fn top(ttl: CacheTtl) -> PromptCache {
    PromptCache {
        ttl,
        mode: CacheMode::Top,
    }
}

#[tokio::test]
async fn the_top_policy_of_one_hour_marks_the_top_the_system_in_blocks_and_the_last_tool() {
    let body = sent(conversation(Some(top(CacheTtl::OneHour)))).await;

    let marker = json!({ "type": "ephemeral", "ttl": "1h" });
    assert_eq!(body["cache_control"], marker);
    assert_eq!(
        body["system"],
        json!([{
            "type": "text",
            "text": "Você é o Trama.\n\nAviso do runtime.",
            "cache_control": marker,
        }])
    );
    assert_eq!(body["tools"][0].get("cache_control"), None);
    assert_eq!(body["tools"][1]["cache_control"], marker);
    assert!(!body["messages"].to_string().contains("cache_control"));
}

#[tokio::test]
async fn the_top_policy_of_five_minutes_marks_the_same_points_with_the_marker_of_five_minutes() {
    let body = sent(conversation(Some(top(CacheTtl::FiveMinutes)))).await;

    let marker = json!({ "type": "ephemeral" });
    assert_eq!(body["cache_control"], marker);
    assert_eq!(body["system"][0]["cache_control"], marker);
    assert_eq!(body["tools"][1]["cache_control"], marker);
    assert!(!body["messages"].to_string().contains("cache_control"));
}

#[tokio::test]
async fn a_request_without_a_policy_goes_without_any_marker_whatever_the_intent() {
    for intent in [Intent::Conversation, Intent::Summary, Intent::CommitMessage] {
        let mut request = conversation(None);
        request.intent = intent;

        let body = sent(request).await;

        assert!(
            !body.to_string().contains("cache_control"),
            "{intent:?}: {body}"
        );
        assert_eq!(body["system"], "Você é o Trama.\n\nAviso do runtime.");
    }
}

#[tokio::test]
async fn the_explicit_policy_marks_only_the_last_block_of_the_last_message() {
    let mut request = conversation(Some(PromptCache {
        ttl: CacheTtl::FiveMinutes,
        mode: CacheMode::Explicit,
    }));
    request.messages.push(blocks(
        Role::User,
        vec![
            ContentBlock::Text {
                text: "Primeiro".to_owned(),
            },
            ContentBlock::Text {
                text: "Último".to_owned(),
            },
        ],
    ));

    let body = sent(request).await;

    let messages = body["messages"].as_array().unwrap();
    let last = &messages[messages.len() - 1]["content"];
    assert_eq!(
        last[1],
        json!({ "type": "text", "text": "Último", "cache_control": { "type": "ephemeral" } })
    );
    assert_eq!(last[0].get("cache_control"), None);
    let marked = body.to_string().matches("cache_control").count();
    assert_eq!(marked, 1, "{body}");
    assert_eq!(body["system"], "Você é o Trama.\n\nAviso do runtime.");
}

#[tokio::test]
async fn the_explicit_marker_skips_a_reasoning_block_at_the_end() {
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Oi"),
            blocks(
                Role::Assistant,
                vec![
                    ContentBlock::Text {
                        text: "Pensando".to_owned(),
                    },
                    ContentBlock::Thinking(Reasoning::Anthropic {
                        thinking: "hmm".to_owned(),
                        signature: "sig".to_owned(),
                    }),
                ],
            ),
        ],
        1024,
    );
    request.prompt_cache = Some(PromptCache {
        ttl: CacheTtl::FiveMinutes,
        mode: CacheMode::Explicit,
    });

    let body = sent(request).await;

    let last = &body["messages"][1]["content"];
    assert_eq!(last[0]["cache_control"], json!({ "type": "ephemeral" }));
    assert_eq!(last[1].get("cache_control"), None);
}

#[test]
fn the_estimate_of_the_input_is_the_same_with_and_without_the_cache() {
    let without = conversation(None).estimated_input_tokens();

    for cache in [
        top(CacheTtl::OneHour),
        top(CacheTtl::FiveMinutes),
        PromptCache {
            ttl: CacheTtl::FiveMinutes,
            mode: CacheMode::Explicit,
        },
    ] {
        assert_eq!(conversation(Some(cache)).estimated_input_tokens(), without);
    }
}

#[tokio::test]
async fn a_refused_marker_fails_as_any_other_error_without_a_new_attempt_without_cache() {
    let server = TestServer::start().await;
    server.reply(api_error(
        400,
        "invalid_request_error",
        "cache_control is not supported",
    ));
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &message_end("end_turn", 1),
    ));

    let events = collect(provider(&server).stream(
        conversation(Some(top(CacheTtl::OneHour))),
        CancellationToken::new(),
    ))
    .await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::InvalidRequest);
    assert_eq!(failure.status, Some(400));
    assert_eq!(server.requests().len(), 1);
}

/// Os corpos que um provider de outra API recebeu para o mesmo request sem e com a política.
async fn without_and_with<P: Provider>(
    provider: impl Fn(&TestServer) -> P,
    model: &str,
) -> (Value, Value) {
    let server = TestServer::start().await;
    let mut bodies = Vec::new();
    for cache in [None, Some(top(CacheTtl::OneHour))] {
        server.reply(Reply::json(400, json!({ "error": { "message": "não" } })));
        let mut request = conversation(cache);
        model.clone_into(&mut request.model);
        collect(provider(&server).stream(request, CancellationToken::new())).await;
        bodies.push(server.requests().last().unwrap().json());
    }
    let with = bodies.pop().unwrap();
    (bodies.pop().unwrap(), with)
}

#[tokio::test]
async fn the_responses_the_chat_completions_and_gemini_ignore_the_policy() {
    let (without, with) = without_and_with(common::openai::provider, common::openai::MODEL).await;
    assert_eq!(with, without);
    let (without, with) = without_and_with(common::chat::provider, common::chat::MODEL).await;
    assert_eq!(with, without);
    let (without, with) = without_and_with(common::gemini::provider, common::gemini::MODEL).await;
    assert_eq!(with, without);
    assert!(!with.to_string().contains("cache_control"));
}
