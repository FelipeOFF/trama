//! O freio de repetição pela API do runtime (H15): a mesma tool com a mesma entrada em 3 rodadas
//! seguidas, sem mudança no disco, avisa o modelo no transcript, e mais 2 rodadas sem edição
//! bem-sucedida encerram o turno como `completed`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::anthropic::{
    compaction_block, listed, listing, message_end, message_start, text_block,
};
use common::{Ending, Env, Piece, Reply, TestServer, eventually, finish, next, tool_use_block};
use serde_json::{Value, json};
use trama_core::{CompactionMethod, ContentBlock, Role, StopReason, TurnState};
use trama_runtime::{Prompt, TurnEvent};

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
    let fourth = common::without_checkout_path(&requests[3].json());
    assert_eq!(
        fourth["messages"][7],
        json!({ "role": "user", "content": [{ "type": "text", "text": WARNING }] })
    );
    assert_eq!(fourth["messages"].as_array().unwrap().len(), 8);
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    let conversation = common::conversation(&transcript.turns[0].messages);
    let last = conversation.last().unwrap();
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

fn repeated_reads_with_summaries(server: &TestServer) {
    for number in 0..5 {
        let text = if matches!(number, 2 | 3) {
            "long response ".repeat(8_000)
        } else {
            String::new()
        };
        server.reply(Reply::sse(
            message_start(&format!("msg_{number}"), 10)
                + &text_block(0, &[&text])
                + &tool_use_block(1, &format!("toolu_{number}"), "read_file", &read())
                + &message_end("tool_use", 5),
        ));
        if matches!(number, 2 | 3) {
            server.reply(Reply::sse(
                message_start("summary", 10)
                    + &text_block(0, &["<summary>The file was read.</summary>"])
                    + &message_end("end_turn", 5),
            ));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn summaries_preserve_the_warning_and_do_not_count_as_rounds() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let mut model = listed("claude-haiku-4-5", 32_000);
    model["max_input_tokens"] = json!(20_000);
    server.always("GET", "/v1/models", listing(vec![model]));
    repeated_reads_with_summaries(&server);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Leia").with_model("anthropic/claude-haiku-4-5".parse().unwrap()),
        )
        .await
        .unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event,
                TurnEvent::Compacted {
                    method: CompactionMethod::Summary
                }
            ))
            .count(),
        2
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TurnEvent::RepeatedToolCall { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TurnEvent::ToolLoopStopped { .. }))
            .count(),
        1
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 7);
    for index in [4, 6] {
        let body = requests[index].json();
        let warnings = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().unwrap())
            .filter(|block| block["text"] == WARNING)
            .count();
        assert_eq!(warnings, 1, "request {index}: {body}");
    }
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    let record = &transcript.turns[0];
    assert_eq!(record.compactions.len(), 2);
    let warning = common::conversation(&record.messages)
        .into_iter()
        .find(|message| {
            message.content
                == [ContentBlock::Text {
                    text: WARNING.to_owned(),
                }]
        })
        .unwrap();
    let cut = common::conversation(&record.messages)
        .into_iter()
        .find(|message| message.id == record.compactions[1].through)
        .unwrap();
    assert!(warning.seq < cut.seq);
    assert_eq!(
        common::conversation(&record.messages)
            .last()
            .unwrap()
            .content,
        [ContentBlock::Text {
            text: STOPPED.to_owned()
        }]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_before_a_native_marker_resets_the_warning_for_the_round() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    for number in 0..3 {
        server.reply(round(number, "read_file", &read()));
    }
    let edit = json!({ "path": "a.txt", "edits": [{ "old_string": "a", "new_string": "b" }] });
    server.reply(Reply::sse(
        message_start("editing", 10)
            + &tool_use_block(0, "edit", "edit_file", &edit)
            + &compaction_block(1, Some("The file was edited."))
            + &tool_use_block(2, "read", "read_file", &read())
            + &message_end("tool_use", 5),
    ));
    for number in 4..6 {
        server.reply(round(number, "read_file", &read()));
    }
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));

    let (events, outcome) = finish(env.start("Leia e edite").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(event, TurnEvent::RepeatedToolCall { .. }))
            .count(),
        1
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::ToolLoopStopped { .. }))
    );
    assert!(events.iter().any(|event| matches!(
        event,
        TurnEvent::Compacted {
            method: CompactionMethod::Anthropic
        }
    )));
    assert_eq!(
        fs::read_to_string(env.project().join("a.txt")).unwrap(),
        "b\n"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 7);
    assert!(
        !common::without_checkout_path(&requests[4].json())["messages"]
            .to_string()
            .contains(WARNING)
    );
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    assert_eq!(transcript.turns[0].compactions.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_external_edit_breaks_the_streak_before_the_warning() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let resume = Arc::new(tokio::sync::Notify::new());
    server.reply(round(0, "read_file", &read()));
    server.reply(
        Reply::sse(message_start("msg_1", 10) + &text_block(0, &["barrier"]))
            .then(Piece::Wait(Arc::clone(&resume)))
            .then(Piece::Bytes(
                (tool_use_block(1, "toolu_1", "read_file", &read()) + &message_end("tool_use", 5))
                    .into_bytes(),
            )),
    );
    server.reply(round(2, "read_file", &read()));
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));
    let mut handle = env.start("Read the file").await;
    loop {
        let event = next(&mut handle).await.expect("missing barrier");
        if matches!(event, TurnEvent::Text { ref text, .. } if text == "barrier") {
            break;
        }
    }
    fs::write(env.project().join("a.txt"), "changed by the person\n").unwrap();
    resume.notify_one();
    let (events, outcome) = finish(handle).await;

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
    assert_eq!(server.requests().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_preserved_by_retry_clears_the_previous_warning() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    for number in 0..3 {
        server.reply(round(number, "read_file", &read()));
    }
    let cut = Arc::new(tokio::sync::Notify::new());
    let edit = json!({ "path": "a.txt", "edits": [{ "old_string": "a", "new_string": "b" }] });
    server.reply(
        Reply::sse(message_start("editing", 10) + &tool_use_block(0, "edit", "edit_file", &edit))
            .then(Piece::Wait(Arc::clone(&cut)))
            .ending(Ending::Cut),
    );
    server.reply(round(4, "read_file", &read()));
    server.reply(round(5, "read_file", &read()));
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));
    let mut handle = env.start("Read and edit").await;
    loop {
        let event = next(&mut handle).await.expect("missing edit");
        if matches!(event, TurnEvent::ToolStarted { ref id, .. } if id == "edit") {
            break;
        }
    }
    let db = env.other_connection();
    eventually(&db, handle.thread(), |transcript| {
        common::conversation(&transcript.turns[0].messages)
            .iter()
            .flat_map(|message| &message.content)
            .any(|block| {
                matches!(block,
            ContentBlock::ToolResult { tool_use_id, is_error: false, .. } if tool_use_id == "edit")
            })
    });
    assert_eq!(
        fs::read_to_string(env.project().join("a.txt")).unwrap(),
        "b\n"
    );
    cut.notify_one();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::ToolLoopStopped { .. })),
        "{events:?}"
    );
    assert_eq!(server.requests().len(), 7);
}

fn paused_read(number: usize, marker: &str, resume: &Arc<tokio::sync::Notify>) -> Reply {
    Reply::sse(message_start(&format!("msg_{number}"), 10) + &text_block(0, &[marker]))
        .then(Piece::Wait(Arc::clone(resume)))
        .then(Piece::Bytes(
            (tool_use_block(1, &format!("toolu_{number}"), "read_file", &read())
                + &message_end("tool_use", 5))
                .into_bytes(),
        ))
}

async fn wait_for_marker(handle: &mut trama_runtime::TurnHandle, marker: &str) {
    loop {
        let event = next(handle).await.expect("missing barrier");
        if matches!(event, TurnEvent::Text { ref text, .. } if text == marker) {
            break;
        }
    }
}

async fn snapshot_failure_and_recovery(warned: bool) {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    let initial = if warned { 3 } else { 1 };
    for number in 0..initial {
        server.reply(round(number, "read_file", &read()));
    }
    let missing = Arc::new(tokio::sync::Notify::new());
    let recovered = Arc::new(tokio::sync::Notify::new());
    server.reply(paused_read(initial, "unavailable", &missing));
    server.reply(paused_read(initial + 1, "recovered", &recovered));
    if !warned {
        server.reply(round(initial + 2, "read_file", &read()));
    }
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));

    let mut handle = env.start("Read the file").await;
    wait_for_marker(&mut handle, "unavailable").await;
    let saved = env.project().with_file_name("temporarily-moved-checkout");
    fs::rename(env.project(), &saved).unwrap();
    missing.notify_one();
    wait_for_marker(&mut handle, "recovered").await;
    fs::rename(&saved, env.project()).unwrap();
    recovered.notify_one();
    let (events, outcome) = finish(handle).await;

    let stop = if warned {
        StopReason::ToolUse
    } else {
        StopReason::EndTurn
    };
    assert_eq!(outcome.turn.state, TurnState::Completed { stop });
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::RepeatedToolCall { .. })),
        "{events:?}"
    );
    assert_eq!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::ToolLoopStopped { .. })),
        warned,
        "{events:?}"
    );
    assert_eq!(server.requests().len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_snapshot_breaks_the_streak_when_the_checkout_returns() {
    snapshot_failure_and_recovery(false).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_snapshot_does_not_erase_a_warning_when_the_checkout_returns() {
    snapshot_failure_and_recovery(true).await;
}

async fn queued_input_resets_the_guard(initial: usize) {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    for number in 0..initial {
        server.reply(round(number, "read_file", &read()));
    }
    let resume = Arc::new(tokio::sync::Notify::new());
    server.reply(paused_read(initial, "queue boundary", &resume));
    for number in initial + 1..initial + 6 {
        server.reply(round(number, "read_file", &read()));
    }

    let mut handle = env.start("Read the file").await;
    let turn = handle.turn();
    wait_for_marker(&mut handle, "queue boundary").await;
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(
            handle.thread(),
            Prompt::text("Read it again with this new instruction"),
        )
        .await
        .unwrap()
        .queued()
        .unwrap();
    resume.notify_one();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.id, turn,
        "the queued input stays in the same turn"
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::ToolUse
        }
    );
    let notices: Vec<_> = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::QueueRead { messages } => {
                assert_eq!(messages.len(), 1);
                assert_eq!(messages[0].turn_id, turn);
                Some("queue")
            }
            TurnEvent::RepeatedToolCall { .. } => Some("warning"),
            TurnEvent::ToolLoopStopped { .. } => Some("stop"),
            TurnEvent::NextTurn { .. } => panic!("the queued input opened another turn"),
            _ => None,
        })
        .collect();
    assert_eq!(notices, ["queue", "warning", "stop"], "{events:?}");
    assert_eq!(server.requests().len(), initial + 6);
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    assert_eq!(transcript.turns.len(), 1);
    assert!(
        env.other_connection()
            .queue(outcome.turn.thread_id)
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_input_before_the_warning_starts_a_new_three_plus_two_count() {
    queued_input_resets_the_guard(2).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_input_after_the_warning_starts_a_new_three_plus_two_count() {
    queued_input_resets_the_guard(3).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_input_on_the_stopping_round_keeps_the_same_turn_running() {
    queued_input_resets_the_guard(4).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn queued_input_during_compaction_does_not_restore_the_previous_warning() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("a.txt"), "a\n").unwrap();
    for number in 0..3 {
        server.reply(round(number, "read_file", &read()));
    }
    let resume = Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::sse(message_start("compacting", 10) + &text_block(0, &["queue boundary"]))
            .then(Piece::Wait(Arc::clone(&resume)))
            .then(Piece::Bytes(
                (compaction_block(1, Some("The file was read."))
                    + &tool_use_block(2, "read_after_marker", "read_file", &read())
                    + &message_end("tool_use", 5))
                    .into_bytes(),
            )),
    );
    for number in 4..6 {
        server.reply(round(number, "read_file", &read()));
    }
    server.reply(Reply::sse(
        message_start("done", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));

    let mut handle = env.start("Read the file").await;
    let turn = handle.turn();
    wait_for_marker(&mut handle, "queue boundary").await;
    let other = env.other_runtime(&server, |options| options).await;
    let instruction = "Read it again with this new instruction";
    other
        .prompt_thread(handle.thread(), Prompt::text(instruction))
        .await
        .unwrap()
        .queued()
        .unwrap();
    resume.notify_one();
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.id, turn);
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert!(
        !events.iter().any(|event| matches!(
            event,
            TurnEvent::RepeatedToolCall { .. } | TurnEvent::ToolLoopStopped { .. }
        )),
        "{events:?}"
    );
    let requests = server.requests();
    assert_eq!(requests.len(), 7);
    for request in &requests[4..] {
        let body = request.json();
        let blocks: Vec<_> = body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().unwrap())
            .collect();
        assert!(
            blocks.iter().any(|block| block["text"] == instruction),
            "{body}"
        );
        assert!(
            !blocks.iter().any(|block| block["text"] == WARNING),
            "{body}"
        );
    }
    let transcript = env
        .other_connection()
        .load_transcript(outcome.turn.thread_id)
        .unwrap();
    assert_eq!(transcript.turns[0].compactions.len(), 1);
    assert_eq!(
        common::conversation(&transcript.turns[0].messages)
            .iter()
            .flat_map(|message| &message.content)
            .filter(|block| matches!(block, ContentBlock::Text { text } if text == WARNING))
            .count(),
        1
    );
}
