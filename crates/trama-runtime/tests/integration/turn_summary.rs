//! The summary of a turn (#171): when a turn ends, the auxiliary model sums up in a sentence what
//! the person asked and what the agent did, and the runtime keeps it with the turn, for the card
//! of the rail of messages. The person marks messages of the thread too.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use common::anthropic::{listed, listing, message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use trama_core::{Purpose, Role, ThreadId};
use trama_db::Transcript;
use trama_runtime::InstanceEvent;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

fn summary(text: &str) -> Reply {
    Reply::sse(message_start("msg_s", 40) + &text_block(0, &[text]) + &message_end("end_turn", 30))
}

fn write_settings(env: &Env, settings: &Value) {
    fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
}

/// Runs a turn with the prompt to its end and waits for its summary request.
async fn finished_turn(env: &Env, prompt: &str) -> ThreadId {
    let handle = env.start(prompt).await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_turn_summaries().await;
    thread
}

async fn transcript(env: &Env, thread: ThreadId) -> Transcript {
    env.runtime.transcript(thread).await.unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_finished_turn_keeps_the_summary_of_what_the_person_asked_and_the_agent_did() {
    let server = TestServer::start().await;
    server.reply(answer("I moved the database to SQLite."));
    server.summary_reply(summary(
        "  The user asked to move the database to SQLite, and the agent moved it.  ",
    ));
    let env = Env::new(&server).await;

    let thread = finished_turn(&env, "Move the database to SQLite").await;

    let transcript = transcript(&env, thread).await;
    assert_eq!(
        transcript.turns[0].summary.as_deref(),
        Some("The user asked to move the database to SQLite, and the agent moved it.")
    );
    let request = server.summary_requests()[0].json();
    assert_eq!(request["model"], "claude-opus-5-5");
    let system = request["system"].as_str().unwrap();
    assert!(system.contains("one finished exchange"), "{system}");
    let asked = request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert_eq!(
        asked,
        "<user_request>\nMove the database to SQLite\n</user_request>\n\
         <agent_response>\nI moved the database to SQLite.\n</agent_response>"
    );
    let usage = env.other_connection().request_usage(thread).unwrap();
    let summaries: Vec<_> = usage
        .iter()
        .filter(|record| record.purpose == Purpose::TurnSummary)
        .collect();
    assert_eq!(summaries.len(), 1, "{usage:?}");
    assert_eq!(summaries[0].model, "claude-opus-5-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_setting_turns_the_summary_off() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    write_settings(&env, &json!({ "turn_summary": { "enabled": false } }));

    let thread = finished_turn(&env, "Fix the parser").await;

    assert!(server.summary_requests().is_empty());
    assert_eq!(transcript(&env, thread).await.turns[0].summary, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_summary_setting_chooses_the_model_of_the_summary() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.summary_reply(summary("The user asked for a fix, and the agent fixed it."));
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        listing(vec![
            listed("claude-opus-5-5", 32_000),
            listed("claude-haiku-4-5", 32_000),
        ]),
    );
    write_settings(
        &env,
        &json!({ "turn_summary": { "model": "anthropic/claude-haiku-4-5" } }),
    );

    let thread = finished_turn(&env, "Fix the parser").await;

    assert_eq!(
        server.summary_requests()[0].json()["model"],
        "claude-haiku-4-5"
    );
    assert!(transcript(&env, thread).await.turns[0].summary.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_without_a_reply_of_the_agent_has_no_summary() {
    let server = TestServer::start().await;
    server.reply(Reply::json(
        400,
        json!({ "type": "error", "error": { "type": "invalid_request_error", "message": "no" } }),
    ));
    let env = Env::new(&server).await;

    let thread = finished_turn(&env, "Fix the parser").await;

    assert!(server.summary_requests().is_empty());
    assert_eq!(transcript(&env, thread).await.turns[0].summary, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_bookmark_of_a_message_stays_with_the_thread_until_removed() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let thread = finished_turn(&env, "Fix the parser").await;
    let message = transcript(&env, thread).await.turns[0]
        .messages
        .iter()
        .rev()
        .find(|message| message.role == Role::User)
        .unwrap()
        .id;
    let mut events = env.runtime.subscribe();

    env.runtime
        .toggle_message_bookmark(thread, message)
        .await
        .unwrap();

    assert_eq!(transcript(&env, thread).await.turns[0].bookmarks, [message]);
    assert!(matches!(
        events.recv().await.unwrap(),
        InstanceEvent::ThreadChanged { thread: changed } if changed == thread
    ));
    let reopened = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(reopened.turns[0].bookmarks, [message]);

    env.runtime
        .toggle_message_bookmark(thread, message)
        .await
        .unwrap();

    assert!(transcript(&env, thread).await.turns[0].bookmarks.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_of_another_thread_cannot_be_bookmarked() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.reply(answer("Done too."));
    let env = Env::new(&server).await;
    let first = finished_turn(&env, "Fix the parser").await;
    let second = finished_turn(&env, "Fix the lexer").await;
    let message = transcript(&env, first).await.turns[0].messages[0].id;

    let refused = env.runtime.toggle_message_bookmark(second, message).await;

    assert!(refused.is_err(), "{refused:?}");
    assert!(transcript(&env, first).await.turns[0].bookmarks.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn simultaneous_bookmark_clicks_each_toggle_the_message() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let thread = finished_turn(&env, "Fix the parser").await;
    let message = transcript(&env, thread).await.turns[0]
        .messages
        .iter()
        .rev()
        .find(|message| message.role == Role::User)
        .unwrap()
        .id;

    let (first, second) = tokio::join!(
        env.runtime.toggle_message_bookmark(thread, message),
        env.runtime.toggle_message_bookmark(thread, message),
    );

    first.unwrap();
    second.unwrap();
    assert!(transcript(&env, thread).await.turns[0].bookmarks.is_empty());
}
