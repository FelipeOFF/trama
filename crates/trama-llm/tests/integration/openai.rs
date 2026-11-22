//! O provider `OpenAI` pela Responses API em SSE: o request, o texto, o raciocínio, as tools, o uso
//! e os motivos de parada (F01, F11, F22, F23).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::external::{AGENT_TURN_TEXT, agent_turn};
use common::openai::{
    MODEL, ask, completed, created, message_item, message_json, provider, reasoning_item,
    reasoning_json, usage, usage_json,
};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::json;
use trama_core::{ContentBlock, Reasoning, Role, StopReason};
use trama_llm::{
    CancellationToken, Effort, Outcome, Provider, Request, StreamEnd, StreamEvent, Thinking,
    ToolChoice, ToolDefinition,
};

use common::anthropic::text;

#[tokio::test]
async fn a_text_turn_streams_the_pieces_and_ends_with_the_usage() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Olá", ", mundo"])
            + &completed(
                "resp_1",
                json!([message_json("msg_1", "Olá, mundo")]),
                usage_json(12, 2, 5),
            ),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
            StreamEvent::Text {
                index: 0,
                text: "Olá".to_owned()
            },
            StreamEvent::Text {
                index: 0,
                text: ", mundo".to_owned()
            },
            StreamEvent::Usage(usage(10, 5, 2)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![text("Olá, mundo")],
                usage: Some(usage(10, 5, 2)),
                attempts: vec![usage(10, 5, 2)],
            }),
        ]
    );
}

#[tokio::test]
async fn the_request_carries_the_bearer_key_and_asks_for_the_encrypted_reasoning_without_storing() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));

    collect(ask(&server, "Oi")).await;

    let requests = server.requests();
    assert_eq!(requests.len(), 1);
    let request = &requests[0];
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/responses");
    assert_eq!(
        request.header("authorization"),
        Some("Bearer chave-de-teste")
    );
    assert_eq!(request.header("content-type"), Some("application/json"));
    assert_eq!(
        request.json(),
        json!({
            "model": MODEL,
            "input": [{ "type": "message", "role": "user", "content": "Oi" }],
            "max_output_tokens": 1024,
            "stream": true,
            "store": false,
            "include": ["reasoning.encrypted_content"]
        })
    );
}

#[tokio::test]
async fn the_reasoning_summary_streams_as_thinking_and_ends_with_the_encrypted_reasoning() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &reasoning_item(
                0,
                "rs_1",
                &[&["Pensando", " no oi"], &["Respondo"]],
                Some("gAAAA-cifrado"),
            )
            + &message_item(1, "msg_1", &["Oi!"])
            + &completed(
                "resp_1",
                json!([
                    reasoning_json(
                        "rs_1",
                        &["Pensando no oi", "Respondo"],
                        Some("gAAAA-cifrado")
                    ),
                    message_json("msg_1", "Oi!")
                ]),
                usage_json(3, 0, 9),
            ),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let reasoning = Reasoning::Responses {
        id: "rs_1".to_owned(),
        encrypted_content: "gAAAA-cifrado".to_owned(),
        summary: vec!["Pensando no oi".to_owned(), "Respondo".to_owned()],
    };
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
            thinking(0, "Pensando"),
            thinking(0, " no oi"),
            thinking(0, "\n\n"),
            thinking(0, "Respondo"),
            StreamEvent::ThinkingDone {
                index: 0,
                reasoning: reasoning.clone()
            },
            StreamEvent::Text {
                index: 1,
                text: "Oi!".to_owned()
            },
            StreamEvent::Usage(usage(3, 9, 0)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![ContentBlock::Thinking(reasoning), text("Oi!")],
                usage: Some(usage(3, 9, 0)),
                attempts: vec![usage(3, 9, 0)],
            }),
        ]
    );
}

#[tokio::test]
async fn a_reasoning_item_without_encrypted_content_keeps_the_summary_as_plain_reasoning() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &reasoning_item(0, "rs_1", &[&["Só resumo"]], None)
            + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [ContentBlock::Thinking(Reasoning::Plain {
            thinking: "Só resumo".to_owned()
        })]
    );
}

fn thinking(index: usize, text: &str) -> StreamEvent {
    StreamEvent::Thinking {
        index,
        text: text.to_owned(),
    }
}

#[tokio::test]
async fn the_next_request_carries_the_transcript_with_the_encrypted_reasoning_intact() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_2") + &completed("resp_2", json!([]), usage_json(1, 0, 1)),
    ));
    let encrypted = "gAAAA+/=cifrado\u{1F512}";
    let transcript = vec![
        message(Role::System, "Responda em português."),
        message(Role::User, "Leia o README"),
        blocks(
            Role::Assistant,
            vec![
                ContentBlock::Thinking(Reasoning::Responses {
                    id: "rs_1".to_owned(),
                    encrypted_content: encrypted.to_owned(),
                    summary: vec!["Vou ler".to_owned(), "Depois respondo".to_owned()],
                }),
                ContentBlock::Thinking(Reasoning::Anthropic {
                    thinking: "de outra API".to_owned(),
                    signature: "sig".to_owned(),
                }),
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: "sem dado".to_owned(),
                }),
                text("Vou ler."),
                ContentBlock::ToolUse {
                    id: "call_1".to_owned(),
                    name: "read".to_owned(),
                    input: json!({ "path": "README.md" }),
                },
            ],
        ),
        blocks(
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: "call_1".to_owned(),
                content: "# Trama".to_owned(),
                is_error: false,
            }],
        ),
    ];
    let mut request = Request::new(MODEL, transcript, 512);
    request.system = Some("Você é o Trama.".to_owned());

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    let body = server.requests()[0].json();
    assert_eq!(
        body["instructions"],
        json!("Você é o Trama.\n\nResponda em português.")
    );
    assert_eq!(
        body["input"],
        json!([
            { "type": "message", "role": "user", "content": "Leia o README" },
            {
                "type": "reasoning", "id": "rs_1", "encrypted_content": encrypted,
                "summary": [
                    { "type": "summary_text", "text": "Vou ler" },
                    { "type": "summary_text", "text": "Depois respondo" }
                ]
            },
            { "type": "message", "role": "assistant", "content": "Vou ler." },
            {
                "type": "function_call", "call_id": "call_1", "name": "read",
                "arguments": "{\"path\":\"README.md\"}"
            },
            { "type": "function_call_output", "call_id": "call_1", "output": "# Trama" }
        ])
    );
}

#[tokio::test]
async fn the_request_carries_the_tools_the_tool_choice_and_the_reasoning_with_its_summary() {
    let server = TestServer::start().await;
    for _ in 0..3 {
        server.reply(Reply::sse(
            created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
        ));
    }
    let schema = json!({ "type": "object", "properties": { "path": { "type": "string" } } });
    let mut with_tools = Request::new(MODEL, vec![message(Role::User, "Oi")], 64);
    with_tools.tools = vec![ToolDefinition {
        name: "read".to_owned(),
        description: "Lê um arquivo".to_owned(),
        input_schema: schema.clone(),
    }];
    with_tools.tool_choice = ToolChoice::None;
    with_tools.thinking = Thinking::Adaptive {
        effort: Some(Effort::High),
    };
    let mut budget = Request::new(MODEL, vec![message(Role::User, "Oi")], 64);
    budget.thinking = Thinking::Budget { tokens: 4096 };
    let mut model_default = Request::new(MODEL, vec![message(Role::User, "Oi")], 64);
    model_default.thinking = Thinking::Adaptive { effort: None };

    for request in [with_tools, budget, model_default] {
        collect(provider(&server).stream(request, CancellationToken::new())).await;
    }

    let bodies: Vec<_> = server
        .requests()
        .iter()
        .map(common::server::Recorded::json)
        .collect();
    assert_eq!(
        bodies[0]["tools"],
        json!([{
            "type": "function", "name": "read", "description": "Lê um arquivo",
            "parameters": schema, "strict": false
        }])
    );
    assert_eq!(bodies[0]["tool_choice"], json!("none"));
    assert_eq!(
        bodies[0]["reasoning"],
        json!({ "effort": "high", "summary": "auto" })
    );
    assert_eq!(bodies[1]["reasoning"], json!({ "summary": "auto" }));
    assert_eq!(bodies[1].get("tools"), None);
    assert_eq!(bodies[1].get("tool_choice"), None);
    assert_eq!(bodies[2]["reasoning"], json!({ "summary": "auto" }));
}

#[tokio::test]
async fn the_turn_of_an_external_agent_goes_to_the_api_as_text() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1") + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));
    let request = Request::new(
        MODEL,
        vec![
            message(Role::User, "Leia o main"),
            agent_turn(),
            message(Role::User, "E agora?"),
        ],
        1024,
    );

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[0].json()["input"],
        json!([
            { "type": "message", "role": "user", "content": "Leia o main" },
            { "type": "message", "role": "assistant", "content": AGENT_TURN_TEXT },
            { "type": "message", "role": "user", "content": "E agora?" },
        ])
    );
}
