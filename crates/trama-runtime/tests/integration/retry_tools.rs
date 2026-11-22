//! O orçamento de retry continua valendo quando uma tentativa já executou tools.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block, usage};
use common::{Ending, Env, Reply, TestServer, finish, tool_use_block};
use serde_json::json;
use trama_core::{FailureCategory, StopReason, TurnState};
use trama_runtime::TurnEvent;

fn tool_response(attempt: u32) -> String {
    message_start(&format!("msg_{attempt}"), 10)
        + &tool_use_block(
            0,
            &format!("toolu_{attempt}"),
            "list_directory",
            &json!({ "path": "." }),
        )
}

#[tokio::test(flavor = "multi_thread")]
async fn repeated_stream_failures_after_tools_exhaust_the_network_retry_budget() {
    let server = TestServer::start().await;
    for attempt in 0..6 {
        server.reply(Reply::sse(tool_response(attempt)).ending(Ending::Cut));
    }
    server.reply(Reply::sse(
        message_start("too_many", 10)
            + &text_block(0, &["O limite de retry foi ultrapassado."])
            + &message_end("end_turn", 1),
    ));
    let env = Env::new(&server).await;
    let (events, outcome) = finish(env.start("Liste os arquivos").await).await;

    assert!(matches!(
        outcome.turn.state,
        TurnState::Failed {
            category: FailureCategory::Network,
            ..
        }
    ));
    assert_eq!(server.requests().len(), 6);
    assert_eq!(outcome.turn.usage, Some(usage(60, 6).resolved(None)));
    assert_eq!(attempts(&events), [1, 2, 3, 4, 5]);
}

fn attempts(events: &[TurnEvent]) -> Vec<u32> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Retrying { attempt, .. } => Some(*attempt),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successful_tool_round_gives_the_next_round_its_own_retry_budget() {
    let server = TestServer::start().await;
    for attempt in 0..3 {
        server.reply(Reply::sse(tool_response(attempt)).ending(Ending::Cut));
    }
    server.reply(Reply::sse(tool_response(3) + &message_end("tool_use", 2)));
    for attempt in 4..7 {
        server.reply(Reply::sse(tool_response(attempt)).ending(Ending::Cut));
    }
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 2),
    ));
    let env = Env::new(&server).await;

    let (events, outcome) = finish(env.start("Liste os arquivos").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(server.requests().len(), 8);
    assert_eq!(outcome.turn.usage, Some(usage(80, 10).resolved(None)));
    assert_eq!(attempts(&events), [1, 2, 3, 1, 2, 3]);
}
