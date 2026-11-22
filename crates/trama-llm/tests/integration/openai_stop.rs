//! Os motivos de parada da Responses, como na referência (F22).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::openai::{
    ask, completed, created, event, function_call_item, function_call_json, incomplete,
    message_item, message_json, refusal_json, usage_json,
};
use common::{Reply, TestServer, collect};
use serde_json::{Value, json};
use trama_core::StopReason;
use trama_llm::{Outcome, StreamEvent};

/// O motivo de parada de um stream concluído, ou pânico se ele terminou de outro jeito.
async fn stop_for(body: String) -> StopReason {
    let server = TestServer::start().await;
    server.reply(Reply::sse(body));
    let events = collect(ask(&server, "Oi")).await;
    match events.last() {
        Some(StreamEvent::End(end)) => match end.outcome {
            Outcome::Completed { stop } => stop,
            ref outcome => panic!("o stream não terminou concluído: {outcome:?}"),
        },
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

fn refusal_pieces(output_index: usize) -> String {
    event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": { "id": "msg_r", "type": "message", "status": "in_progress", "role": "assistant", "content": [] }
    })) + &event(json!({
        "type": "response.refusal.delta",
        "item_id": "msg_r", "output_index": output_index, "content_index": 0, "delta": "Não posso"
    })) + &event(json!({
        "type": "response.refusal.done",
        "item_id": "msg_r", "output_index": output_index, "content_index": 0, "refusal": "Não posso"
    }))
}

fn call(output_index: usize) -> String {
    function_call_item(output_index, "call_1", "read", &["{}"])
}

fn call_json() -> Value {
    function_call_json("fc_call_1", "call_1", "read", "{}")
}

#[tokio::test]
async fn each_ending_of_the_response_maps_to_its_stop_reason() {
    let cases: Vec<(&str, String, StopReason)> = vec![
        (
            "texto e completed",
            message_item(0, "msg_1", &["Oi"])
                + &completed(
                    "r",
                    json!([message_json("msg_1", "Oi")]),
                    usage_json(1, 0, 1),
                ),
            StopReason::EndTurn,
        ),
        (
            "function call e completed",
            call(0) + &completed("r", json!([call_json()]), usage_json(1, 0, 1)),
            StopReason::ToolUse,
        ),
        (
            "pedaços de recusa",
            refusal_pieces(0) + &completed("r", json!([]), usage_json(1, 0, 1)),
            StopReason::Refusal,
        ),
        (
            "recusa só na saída final",
            completed(
                "r",
                json!([refusal_json("msg_r", "Não posso")]),
                usage_json(1, 0, 1),
            ),
            StopReason::Refusal,
        ),
        (
            "recusa na saída vence a function call",
            call(0)
                + &completed(
                    "r",
                    json!([call_json(), refusal_json("msg_r", "Não posso")]),
                    usage_json(1, 0, 1),
                ),
            StopReason::Refusal,
        ),
        (
            "incomplete por max_output_tokens",
            message_item(0, "msg_1", &["Meio"])
                + &incomplete("r", Some("max_output_tokens"), json!([])),
            StopReason::MaxTokens,
        ),
        (
            "incomplete por max_tokens",
            incomplete("r", Some("max_tokens"), json!([])),
            StopReason::MaxTokens,
        ),
        (
            "max_tokens vence a recusa na saída",
            incomplete(
                "r",
                Some("max_output_tokens"),
                json!([refusal_json("msg_r", "Não posso")]),
            ),
            StopReason::MaxTokens,
        ),
        (
            "incomplete por content_filter",
            incomplete("r", Some("content_filter"), json!([])),
            StopReason::Refusal,
        ),
        (
            "incomplete sem motivo fica com a function call gravada",
            call(0) + &incomplete("r", None, json!([call_json()])),
            StopReason::ToolUse,
        ),
        (
            "incomplete sem motivo e sem nada gravado",
            message_item(0, "msg_1", &["Oi"]) + &incomplete("r", None, json!([])),
            StopReason::EndTurn,
        ),
        (
            "incomplete com motivo desconhecido não é max_tokens",
            incomplete("r", Some("max_messages"), json!([])),
            StopReason::EndTurn,
        ),
        (
            "incomplete sem motivo com recusa na saída",
            call(0) + &incomplete("r", None, json!([refusal_json("msg_r", "Não posso")])),
            StopReason::Refusal,
        ),
    ];

    for (case, body, expected) in cases {
        let stop = stop_for(created("r") + &body).await;
        assert_eq!(stop, expected, "{case}");
    }
}

#[tokio::test]
async fn the_refusal_text_is_not_a_block_of_the_answer() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        created("r") + &refusal_pieces(0) + &completed("r", json!([]), usage_json(1, 0, 1)),
    ));

    let events = collect(ask(&server, "Oi")).await;

    let Some(StreamEvent::End(end)) = events.last() else {
        panic!("o stream não terminou com o fim: {events:?}");
    };
    assert_eq!(end.content, []);
}
