//! O freio de repetição pela API do runtime (H15): a mesma tool com a mesma entrada em 3 rodadas
//! seguidas, sem mudança no disco, avisa o modelo no transcript, e mais 2 rodadas sem edição
//! bem-sucedida encerram o turno como `completed`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, Role, StopReason, TurnState};
use trama_runtime::TurnEvent;

const WARNING: &str = "Repeated tool call: `read_file` ran with the same input in 3 rounds in a \
                       row, and nothing changed on disk in between. Change your approach before \
                       the next round. If the next 2 rounds make no successful edit, this turn \
                       ends.";

const STOPPED: &str = "Tool call loop stopped: after the warning about `read_file`, 2 more rounds \
                       went by without a successful edit, so the turn ended here without another \
                       request to the model.";

/// Uma rodada em que o modelo chama a tool `name` com `input`.
fn round(number: usize, name: &str, input: &Value) -> Reply {
    round_with(number, &[(name, input.clone())])
}

/// Uma rodada em que o modelo chama estas tools, na ordem.
fn round_with(number: usize, calls: &[(&str, Value)]) -> Reply {
    let blocks: String = calls
        .iter()
        .enumerate()
        .map(|(index, (name, input))| {
            tool_use_block(index, &format!("toolu_{number}_{index}"), name, input)
        })
        .collect();
    Reply::sse(message_start(&format!("msg_{number}"), 10) + &blocks + &message_end("tool_use", 5))
}

fn read() -> Value {
    json!({ "path": "a.txt" })
}

#[tokio::test(flavor = "multi_thread")]
async fn three_repeated_rounds_warn_the_model_and_two_more_without_an_edit_end_the_turn() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    for number in 0..5 {
        server.reply(round(number, "read_file", &read()));
    }

    let (events, outcome) = finish(env.start("Leia").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    let notices: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(
                event,
                TurnEvent::RepeatedToolCall { .. } | TurnEvent::ToolLoopStopped { .. }
            )
        })
        .collect();
    assert_eq!(
        notices,
        [
            &TurnEvent::RepeatedToolCall {
                name: "read_file".to_owned()
            },
            &TurnEvent::ToolLoopStopped {
                name: "read_file".to_owned()
            },
        ]
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 5);
    let fourth = requests[3].json();
    assert_eq!(
        fourth["messages"][7],
        json!({ "role": "user", "content": [{ "type": "text", "text": WARNING }] })
    );
    assert_eq!(fourth["messages"].as_array().unwrap().len(), 8);
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    let last = transcript.turns[0].messages.last().unwrap();
    assert_eq!(last.role, Role::User);
    assert_eq!(
        last.content,
        [ContentBlock::Text {
            text: STOPPED.to_owned()
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successful_edit_in_a_repeated_round_keeps_the_turn_going() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let edit = json!({ "path": "a.txt", "edits": [{ "old_string": "a", "new_string": "b" }] });
    server.reply(round(0, "read_file", &read()));
    server.reply(round(1, "read_file", &read()));
    server.reply(round_with(2, &[("read_file", read()), ("edit_file", edit)]));
    server.reply(round(3, "read_file", &read()));
    server.reply(round(4, "read_file", &read()));
    server.reply(Reply::sse(
        message_start("msg_fim", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));

    let (events, outcome) = finish(env.start("Leia e edite").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::RepeatedToolCall { .. })),
        "{events:?}"
    );
    assert_eq!(server.requests().len(), 6);
}
