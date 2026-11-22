//! As function calls da Responses: o input parcial reparado a cada pedaço, o input final e o
//! motivo de parada `tool_use` (F14, F22).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{failed, text};
use common::openai::{
    ask, completed, created, event, function_call_item, function_call_json, message_item,
    message_json, usage, usage_json,
};
use common::{Reply, TestServer, collect};
use serde_json::json;
use trama_core::{ContentBlock, FailureCategory, StopReason};
use trama_llm::{Outcome, StreamEnd, StreamEvent};

#[tokio::test]
async fn a_function_call_streams_the_repaired_input_and_ends_with_tool_use() {
    let server = TestServer::start().await;
    let pieces = ["{\"pa", "th\":\"RE", "ADME.md\"}"];
    server.reply(Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Vou ler."])
            + &function_call_item(1, "call_1", "read", &pieces)
            + &completed(
                "resp_1",
                json!([
                    message_json("msg_1", "Vou ler."),
                    function_call_json("fc_call_1", "call_1", "read", &pieces.concat())
                ]),
                usage_json(20, 0, 8),
            ),
    ));

    let events = collect(ask(&server, "Leia o README")).await;

    let input = json!({ "path": "README.md" });
    assert_eq!(
        events,
        [
            StreamEvent::MessageStart {
                id: "resp_1".to_owned()
            },
            StreamEvent::Text {
                index: 0,
                text: "Vou ler.".to_owned()
            },
            StreamEvent::ToolUseStart {
                index: 1,
                id: "call_1".to_owned(),
                name: "read".to_owned()
            },
            StreamEvent::ToolUseInput {
                index: 1,
                input: json!({ "pa": null })
            },
            StreamEvent::ToolUseInput {
                index: 1,
                input: json!({ "path": "RE" })
            },
            StreamEvent::ToolUseInput {
                index: 1,
                input: input.clone()
            },
            StreamEvent::ToolUseDone {
                index: 1,
                id: "call_1".to_owned(),
                name: "read".to_owned(),
                input: input.clone()
            },
            StreamEvent::Usage(usage(20, 8, 0)),
            StreamEvent::End(StreamEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::ToolUse
                },
                content: vec![
                    text("Vou ler."),
                    ContentBlock::ToolUse {
                        id: "call_1".to_owned(),
                        name: "read".to_owned(),
                        input
                    }
                ],
                usage: Some(usage(20, 8, 0)),
                attempts: vec![usage(20, 8, 0)],
            }),
        ]
    );
}

#[tokio::test]
async fn a_function_call_without_argument_pieces_takes_the_arguments_of_the_final_item() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &event(json!({
                "type": "response.output_item.added",
                "output_index": 0,
                "item": {
                    "id": "fc_1", "type": "function_call", "status": "in_progress",
                    "call_id": "call_1", "name": "list", "arguments": ""
                }
            }))
            + &event(json!({
                "type": "response.output_item.done",
                "output_index": 0,
                "item": function_call_json("fc_1", "call_1", "list", "{\"dir\":\"src\"}")
            }))
            + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));

    let events = collect(ask(&server, "Liste")).await;

    let (outcome, content) = completed_with(&events);
    assert_eq!(outcome, StopReason::ToolUse);
    assert_eq!(
        content,
        [ContentBlock::ToolUse {
            id: "call_1".to_owned(),
            name: "list".to_owned(),
            input: json!({ "dir": "src" })
        }]
    );
}

#[tokio::test]
async fn a_function_call_that_comes_only_in_the_final_output_is_still_called() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &message_item(0, "msg_1", &["Já leio."])
            + &completed(
                "resp_1",
                json!([
                    message_json("msg_1", "Já leio."),
                    function_call_json("fc_1", "call_1", "read", "{\"path\":\"a.rs\"}"),
                    function_call_json("fc_2", "call_2", "read", "")
                ]),
                usage_json(1, 0, 1),
            ),
    ));

    let events = collect(ask(&server, "Leia")).await;

    let (outcome, content) = completed_with(&events);
    assert_eq!(outcome, StopReason::ToolUse);
    assert_eq!(
        content,
        [
            text("Já leio."),
            ContentBlock::ToolUse {
                id: "call_1".to_owned(),
                name: "read".to_owned(),
                input: json!({ "path": "a.rs" })
            },
            ContentBlock::ToolUse {
                id: "call_2".to_owned(),
                name: "read".to_owned(),
                input: json!({})
            }
        ]
    );
}

#[tokio::test]
async fn invalid_final_arguments_fail_the_turn_as_internal() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("resp_1")
            + &function_call_item(0, "call_1", "read", &["{\"path\":", "]"])
            + &completed("resp_1", json!([]), usage_json(1, 0, 1)),
    ));

    let events = collect(ask(&server, "Leia")).await;

    let (failure, _) = failed(&events);
    assert_eq!(failure.category, FailureCategory::Internal);
    assert_eq!(failure.status, None);
}

/// O motivo de parada e os blocos de um stream concluído, ou pânico se ele terminou de outro jeito.
fn completed_with(events: &[StreamEvent]) -> (StopReason, Vec<ContentBlock>) {
    match events.last() {
        Some(StreamEvent::End(StreamEnd {
            outcome: Outcome::Completed { stop },
            content,
            ..
        })) => (*stop, content.clone()),
        _ => panic!("o stream não terminou concluído: {events:?}"),
    }
}
