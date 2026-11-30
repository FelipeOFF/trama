//! Editing an earlier message of the person (L17, #141): the runtime removes the message and
//! everything after it in one write, and opens a turn with the edited text, as the reference's
//! "Sending this edit will remove later messages…".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, Reply, TestServer, finish, next, text_blocks, tool_use_block};
use serde_json::json;
use trama_core::{MessageId, Role, StopReason, ThreadId, TurnState};
use trama_db::{DbError, Transcript};
use trama_runtime::{Prompt, RuntimeError, TurnEvent};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A reply that streams `text` and hangs, with the connection open, until the turn gives it up.
fn hanging(text: &str) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": text })),
    )
    .ending(Ending::Hang)
}

/// A thread whose turns were prompted with the texts, in order, each one answered.
async fn thread_with(env: &Env, prompts: &[&str]) -> ThreadId {
    let first = env.start(prompts[0]).await;
    let thread = first.thread();
    finish(first).await;
    for prompt in &prompts[1..] {
        let handle = env
            .runtime
            .prompt_thread(thread, Prompt::text(*prompt))
            .await
            .unwrap()
            .started()
            .unwrap();
        finish(handle).await;
    }
    thread
}

fn transcript(env: &Env, thread: ThreadId) -> Transcript {
    env.other_connection().load_transcript(thread).unwrap()
}

/// The role and text of each message of the thread, the notices for the agent left out, as the
/// state block the turn adds after its prompt.
fn shape(transcript: &Transcript) -> Vec<(Role, String)> {
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .map(|message| {
            let text = message
                .content
                .iter()
                .filter_map(|block| match block {
                    trama_core::ContentBlock::Text { text } if !text.starts_with('<') => {
                        Some(text.as_str())
                    }
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("");
            (message.role, text)
        })
        .filter(|(_, text)| !text.is_empty())
        .collect()
}

/// The prompt that opened the turn at the index.
fn prompt_of(transcript: &Transcript, turn: usize) -> MessageId {
    transcript.turns[turn].messages[0].id
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_a_message_removes_it_and_the_later_ones_and_opens_a_turn_with_the_new_text() {
    let server = TestServer::start().await;
    for text in ["One", "Two", "Three", "Edited answer"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let thread = thread_with(&env, &["First", "Second", "Third"]).await;
    let before = transcript(&env, thread);

    let handle = env
        .runtime
        .edit_message(
            thread,
            prompt_of(&before, 1),
            Prompt::text("Second, edited"),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let after = transcript(&env, thread);
    assert_eq!(after.turns.len(), 2);
    assert_eq!(after.turns[0], before.turns[0]);
    assert_eq!(
        shape(&after),
        [
            (Role::User, "First".to_owned()),
            (Role::Assistant, "One".to_owned()),
            (Role::User, "Second, edited".to_owned()),
            (Role::Assistant, "Edited answer".to_owned()),
        ]
    );
    let asked = common::without_checkout_path(&server.requests().last().unwrap().json());
    assert_eq!(
        asked["messages"],
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "First" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "One" }] },
            { "role": "user", "content": [{ "type": "text", "text": "Second, edited" }] },
        ])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_the_first_message_starts_the_conversation_over_after_tool_calls() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "list_directory", &json!({ "path": "." }))
            + &message_end("tool_use", 5),
    ));
    server.reply(answer("Listed"));
    server.reply(answer("Fresh"));
    let env = Env::new(&server).await;
    let thread = thread_with(&env, &["Look around"]).await;
    let before = transcript(&env, thread);
    assert!(before.turns[0].messages.len() > 2);

    let handle = env
        .runtime
        .edit_message(thread, prompt_of(&before, 0), Prompt::text("Say hi"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    assert_eq!(
        shape(&transcript(&env, thread)),
        [
            (Role::User, "Say hi".to_owned()),
            (Role::Assistant, "Fresh".to_owned()),
        ]
    );
    let status = env.other_connection().thread_state(thread).unwrap();
    assert_eq!(status.status, trama_core::ThreadStatus::Idle);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_with_a_turn_running_refuses_the_edit_and_keeps_its_transcript() {
    let server = TestServer::start().await;
    server.reply(answer("One"));
    server.reply(hanging("Working"));
    let env = Env::new(&server).await;
    let thread = thread_with(&env, &["First"]).await;
    let mut running = env
        .runtime
        .prompt_thread(thread, Prompt::text("Second"))
        .await
        .unwrap()
        .started()
        .unwrap();
    while !matches!(next(&mut running).await, Some(TurnEvent::Text { .. })) {}
    let before = transcript(&env, thread);

    let refused = env
        .runtime
        .edit_message(thread, prompt_of(&before, 0), Prompt::text("Changed"))
        .await
        .unwrap_err();

    assert!(
        matches!(refused, RuntimeError::Db(DbError::EditWhileRunning { .. })),
        "{refused:?}"
    );
    assert_eq!(transcript(&env, thread), before);
    running.cancel();
    finish(running).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_prompt_that_opened_a_turn_can_be_edited_and_a_removed_one_is_gone() {
    let server = TestServer::start().await;
    for text in ["One", "Two", "Again"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let thread = thread_with(&env, &["First", "Second"]).await;
    let before = transcript(&env, thread);
    let reply = before.turns[0]
        .messages
        .iter()
        .find(|message| message.role == Role::Assistant)
        .unwrap()
        .id;

    let refused = env
        .runtime
        .edit_message(thread, reply, Prompt::text("Not mine"))
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            RuntimeError::Db(DbError::MessageNotEditable { .. })
        ),
        "{refused:?}"
    );
    assert_eq!(transcript(&env, thread), before);

    let handle = env
        .runtime
        .edit_message(thread, prompt_of(&before, 0), Prompt::text("Restart"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;
    let stale = env
        .runtime
        .edit_message(thread, prompt_of(&before, 1), Prompt::text("Too late"))
        .await
        .unwrap_err();
    assert!(
        matches!(stale, RuntimeError::Db(DbError::NotFound { .. })),
        "{stale:?}"
    );
    assert_eq!(text_blocks("Restart"), {
        let after = transcript(&env, thread);
        let content = after.turns[0].messages[0].content.clone();
        content
            .into_iter()
            .filter(|block| !matches!(block, trama_core::ContentBlock::Text { text } if text.starts_with('<')))
            .collect::<Vec<_>>()
    });
}
