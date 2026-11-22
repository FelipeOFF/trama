//! A Chat Completions num provider custom: o request, o texto, o raciocínio, as tool calls
//! montadas pelo índice, o uso e os motivos de parada (F17, F22).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::failed;
use common::anthropic::text;
use common::chat::{
    MODEL, ask, call_arguments, call_start, chunk, content, done, finish, provider, role, usage,
    usage_chunk,
};
use common::external::{AGENT_TURN_TEXT, agent_turn};
use common::{Reply, TestServer, blocks, collect, message};
use serde_json::json;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, StopReason};
use trama_llm::{
    CancellationToken, Outcome, Provider, Request, StreamEnd, StreamEvent, ToolChoice,
    ToolDefinition,
};

#[tokio::test]
async fn a_text_turn_streams_the_pieces_and_ends_with_the_usage() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &content("Olá")
            + &content(", mundo")
            + &finish("stop")
            + &usage_chunk(12, 2, 5)
            + &done(),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "chatcmpl-1".to_owned()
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
    let requests = server.requests();
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/chat/completions");
    let body = requests[0].json();
    assert_eq!(body["stream"], true);
    assert_eq!(body["stream_options"]["include_usage"], true);
    // Sem tools, o request não fala de tools.
    assert_eq!(body.get("tools"), None);
    assert_eq!(body.get("tool_choice"), None);
}

#[tokio::test]
async fn parallel_tool_calls_are_assembled_by_their_index_and_end_with_tool_use() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &content("Vou ler os dois.")
            + &call_start(0, "call_a", "read")
            + &call_start(1, "call_b", "read")
            + &call_arguments(0, "{\"path\":\"RE")
            + &call_arguments(1, "{\"path\":\"src/")
            + &call_arguments(0, "ADME.md\"}")
            + &call_arguments(1, "lib.rs\"}")
            + &finish("tool_calls")
            + &usage_chunk(20, 0, 9)
            + &done(),
    ));

    let events = collect(ask(&server, "Leia o README e o lib.rs")).await;

    let readme = json!({ "path": "README.md" });
    let lib = json!({ "path": "src/lib.rs" });
    let call = |index: usize, id: &str, input: &serde_json::Value| StreamEvent::ToolUseDone {
        index,
        id: id.to_owned(),
        name: "read".to_owned(),
        input: input.clone(),
    };
    assert_eq!(
        events[1..],
        [
            StreamEvent::Text {
                index: 0,
                text: "Vou ler os dois.".to_owned()
            },
            StreamEvent::ToolUseStart {
                index: 1,
                id: "call_a".to_owned(),
                name: "read".to_owned()
            },
            StreamEvent::ToolUseStart {
                index: 2,
                id: "call_b".to_owned(),
                name: "read".to_owned()
            },
            StreamEvent::ToolUseInput {
                index: 1,
                input: json!({ "path": "RE" })
            },
            StreamEvent::ToolUseInput {
                index: 2,
                input: json!({ "path": "src/" })
            },
            StreamEvent::ToolUseInput {
                index: 1,
                input: readme.clone()
            },
            StreamEvent::ToolUseInput {
                index: 2,
                input: lib.clone()
            },
            call(1, "call_a", &readme),
            call(2, "call_b", &lib),
            StreamEvent::Usage(usage(20, 9, 0)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::ToolUse
                },
                content: vec![
                    text("Vou ler os dois."),
                    ContentBlock::ToolUse {
                        id: "call_a".to_owned(),
                        name: "read".to_owned(),
                        input: readme
                    },
                    ContentBlock::ToolUse {
                        id: "call_b".to_owned(),
                        name: "read".to_owned(),
                        input: lib
                    },
                ],
                usage: Some(usage(20, 9, 0)),
                attempts: vec![usage(20, 9, 0)],
            }),
        ]
    );
}

#[tokio::test]
async fn a_tool_call_without_index_opens_the_first_call_and_feeds_the_only_open_one() {
    let server = TestServer::start().await;
    let unindexed = |delta: serde_json::Value| chunk(json!({ "tool_calls": [delta] }), None);
    server.reply(Reply::sse(
        role()
            + &unindexed(
                json!({ "id": "call_1", "function": { "name": "list", "arguments": "{\"di" } }),
            )
            + &unindexed(json!({ "function": { "arguments": "r\":\"src\"}" } }))
            + &finish("tool_calls")
            + &done(),
    ));

    let events = collect(ask(&server, "Liste")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(
        end.content,
        [ContentBlock::ToolUse {
            id: "call_1".to_owned(),
            name: "list".to_owned(),
            input: json!({ "dir": "src" })
        }]
    );
}

#[tokio::test]
async fn a_tool_call_piece_without_index_with_two_open_calls_fails() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &call_start(0, "call_a", "read")
            + &call_start(1, "call_b", "read")
            + &chunk(
                json!({ "tool_calls": [{ "function": { "arguments": "{}" } }] }),
                None,
            )
            + &finish("tool_calls")
            + &done(),
    ));

    let events = collect(ask(&server, "Leia")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Internal);
    assert_eq!(failure.status, None);
    assert!(
        failure.message.contains("sem índice") && failure.message.contains('2'),
        "{}",
        failure.message
    );
    // As duas chamadas abertas ficam no parcial, para o runtime dar a elas saída de falha.
    assert_eq!(end.content.len(), 2);
}

#[tokio::test]
async fn a_tool_call_left_open_by_a_stop_ends_with_its_final_input() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &call_start(0, "call_a", "read")
            + &call_arguments(0, "{\"path\":")
            + &call_arguments(0, "\"README.md\"}")
            + &finish("stop")
            + &done(),
    ));

    let events = collect(ask(&server, "Leia")).await;

    let readme = json!({ "path": "README.md" });
    assert_eq!(
        events[events.len() - 2..],
        [
            StreamEvent::ToolUseDone {
                index: 0,
                id: "call_a".to_owned(),
                name: "read".to_owned(),
                input: readme.clone()
            },
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![ContentBlock::ToolUse {
                    id: "call_a".to_owned(),
                    name: "read".to_owned(),
                    input: readme
                }],
                usage: None,
                attempts: vec![],
            }),
        ]
    );
}

#[tokio::test]
async fn a_tool_call_cut_by_the_length_limit_fails_as_internal() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &call_start(0, "call_a", "write")
            + &call_arguments(0, "{\"path\":\"a.md\",\"text\":\"come")
            + &finish("length")
            + &done(),
    ));

    let events = collect(ask(&server, "Escreva")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Internal);
    assert!(
        failure.message.contains("write") && failure.message.contains("call_a"),
        "{}",
        failure.message
    );
    // A chamada fica no parcial com o último input reparado.
    assert_eq!(
        end.content,
        [ContentBlock::ToolUse {
            id: "call_a".to_owned(),
            name: "write".to_owned(),
            input: json!({ "path": "a.md", "text": "come" })
        }]
    );
}

#[tokio::test]
async fn the_finish_reason_becomes_the_stop_reason_of_the_reference() {
    let table = [
        ("tool_calls", StopReason::ToolUse),
        ("length", StopReason::MaxTokens),
        ("stop", StopReason::EndTurn),
        ("content_filter", StopReason::EndTurn),
        ("function_call", StopReason::EndTurn),
        ("algo_novo", StopReason::EndTurn),
    ];
    let server = TestServer::start().await;
    for (reason, expected) in table {
        server.reply(Reply::sse(
            role() + &content("…") + &finish(reason) + &done(),
        ));

        let events = collect(ask(&server, "Oi")).await;

        let Some(StreamEvent::End(end)) = events.last() else {
            panic!("o stream não terminou com o fim: {events:?}");
        };
        assert_eq!(
            end.outcome,
            Outcome::Completed { stop: expected },
            "finish_reason {reason}"
        );
    }
}

#[tokio::test]
async fn a_body_that_ends_after_the_finish_reason_without_done_still_completes() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(role() + &content("Oi") + &finish("length")));

    let events = collect(ask(&server, "Oi")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::MaxTokens
        }
    );
}

#[tokio::test]
async fn a_body_cut_before_the_finish_reason_is_a_network_failure() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(role() + &content("Oi, tudo")));

    let events = collect(ask(&server, "Oi")).await;

    let (failure, end) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Network);
    assert_eq!(end.content, [text("Oi, tudo")]);
}

#[tokio::test]
async fn the_reasoning_pieces_of_either_field_form_a_block_before_the_text() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &chunk(json!({ "reasoning_content": "Penso" }), None)
            + &chunk(json!({ "reasoning": ", logo" }), None)
            + &content("Existo.")
            + &finish("stop")
            + &done(),
    ));

    let events = collect(ask(&server, "Oi")).await;

    assert_eq!(
        events[1..4],
        [
            StreamEvent::Thinking {
                index: 0,
                text: "Penso".to_owned()
            },
            StreamEvent::Thinking {
                index: 0,
                text: ", logo".to_owned()
            },
            StreamEvent::Text {
                index: 1,
                text: "Existo.".to_owned()
            },
        ]
    );
    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "Penso, logo".to_owned()
            }),
            text("Existo.")
        ]
    );
}

#[tokio::test]
async fn the_request_carries_the_transcript_the_tool_calls_their_results_and_the_tools() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(role() + &finish("stop") + &done()));
    let schema = json!({ "type": "object", "properties": { "path": { "type": "string" } } });
    let mut request = Request::new(
        MODEL,
        vec![
            message(Role::System, "Regras extras."),
            message(Role::User, "Leia o README"),
            blocks(
                Role::Assistant,
                vec![
                    ContentBlock::Thinking(Reasoning::Plain {
                        thinking: "Preciso ler.".to_owned(),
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
                vec![
                    ContentBlock::ToolResult {
                        tool_use_id: "call_1".to_owned(),
                        content: "# Trama".to_owned(),
                        is_error: false,
                    },
                    text("E agora?"),
                ],
            ),
            blocks(
                Role::Assistant,
                vec![ContentBlock::ToolUse {
                    id: "call_2".to_owned(),
                    name: "read".to_owned(),
                    input: json!({}),
                }],
            ),
            blocks(
                Role::User,
                vec![ContentBlock::ToolResult {
                    tool_use_id: "call_2".to_owned(),
                    content: "sem path".to_owned(),
                    is_error: true,
                }],
            ),
        ],
        512,
    );
    request.system = Some("Você é o Trama.".to_owned());
    request.tools = vec![ToolDefinition {
        name: "read".to_owned(),
        description: "Lê um arquivo".to_owned(),
        input_schema: schema.clone(),
    }];
    request.tool_choice = ToolChoice::None;

    collect(provider(&server).stream(request, CancellationToken::new())).await;

    assert_eq!(
        server.requests()[0].json(),
        json!({
            "model": MODEL,
            "messages": [
                { "role": "system", "content": "Você é o Trama.\n\nRegras extras." },
                { "role": "user", "content": "Leia o README" },
                {
                    "role": "assistant",
                    "content": "Vou ler.",
                    "tool_calls": [{
                        "id": "call_1", "type": "function",
                        "function": { "name": "read", "arguments": "{\"path\":\"README.md\"}" }
                    }]
                },
                { "role": "tool", "tool_call_id": "call_1", "content": "# Trama" },
                { "role": "user", "content": "E agora?" },
                {
                    "role": "assistant",
                    "content": null,
                    "tool_calls": [{
                        "id": "call_2", "type": "function",
                        "function": { "name": "read", "arguments": "{}" }
                    }]
                },
                { "role": "tool", "tool_call_id": "call_2", "content": "sem path" }
            ],
            "max_tokens": 512,
            "stream": true,
            "stream_options": { "include_usage": true },
            "tools": [{
                "type": "function",
                "function": { "name": "read", "description": "Lê um arquivo", "parameters": schema }
            }],
            "tool_choice": "none"
        })
    );
}

#[tokio::test]
async fn a_piece_with_the_reasoning_in_both_fields_counts_once() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        role()
            + &chunk(
                json!({ "reasoning_content": "Penso", "reasoning": "Penso" }),
                None,
            )
            + &finish("stop")
            + &done(),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.content,
        [ContentBlock::Thinking(Reasoning::Plain {
            thinking: "Penso".to_owned()
        })]
    );
}

#[tokio::test]
async fn the_turn_of_an_external_agent_goes_to_the_api_as_text() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(role() + &finish("stop") + &done()));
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
        server.requests()[0].json()["messages"],
        json!([
            { "role": "user", "content": "Leia o main" },
            { "role": "assistant", "content": AGENT_TURN_TEXT },
            { "role": "user", "content": "E agora?" },
        ])
    );
}
