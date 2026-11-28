//! The fork of a thread (L32, L39, #142): a new thread that starts with the transcript of another
//! through a message, in its own copy of the checkout (L43), while the thread it came from does not
//! change. Send to Fork sends a prompt to a new fork, and Start Review opens a fork that walks
//! through the changes. The copy itself is covered in `fork_isolation`.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{block_start, delta, message_end, message_start, text_block};
use common::{Ending, Env, Reply, TestServer, finish, next};
use serde_json::json;
use trama_core::{MessageId, Role, ThreadId};
use trama_db::{DbError, Transcript};
use trama_runtime::{Prompt, REVIEW_PROMPT, RuntimeError, Sent, ThreadSummary, TurnEvent};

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

/// The role and text of each message of the thread, the notices for the agent left out.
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

fn texts(pairs: &[(Role, &str)]) -> Vec<(Role, String)> {
    pairs
        .iter()
        .map(|(role, text)| (*role, (*text).to_owned()))
        .collect()
}

/// The last message of the turn at the index.
fn last_of(transcript: &Transcript, turn: usize) -> MessageId {
    transcript.turns[turn].messages.last().unwrap().id
}

/// The messages of the request, with the agent told it works in its own copy, which the request
/// carries last and the result leaves out.
fn told_isolated(request: &serde_json::Value) -> serde_json::Value {
    let mut messages = request["messages"].as_array().unwrap().clone();
    let notice = messages.pop().unwrap();
    assert!(
        notice["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("<isolated-checkout>"),
        "{notice}"
    );
    serde_json::Value::Array(messages)
}

async fn listed(env: &Env, thread: ThreadId) -> ThreadSummary {
    env.runtime
        .workspace_threads()
        .await
        .unwrap()
        .into_iter()
        .flat_map(|workspace| workspace.threads)
        .find(|summary| summary.thread.id == thread)
        .expect("the thread is listed")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_starts_with_the_transcript_through_the_message_and_the_origin_does_not_change() {
    let server = TestServer::start().await;
    for text in ["One", "Two", "Three"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let origin = thread_with(&env, &["First", "Second", "Third"]).await;
    let before = transcript(&env, origin);
    let version = env
        .other_connection()
        .thread(origin)
        .unwrap()
        .mutation_version;

    let fork = env
        .runtime
        .fork_thread(origin, Some(last_of(&before, 1)))
        .await
        .unwrap();

    assert_ne!(fork.id, origin);
    let original = env.other_connection().thread(origin).unwrap();
    assert_ne!(
        fork.checkout_id, original.checkout_id,
        "the fork works in its own copy"
    );
    assert_eq!(fork.workspace_id, original.workspace_id);
    assert_eq!(fork.title, original.title);
    assert_eq!(
        shape(&transcript(&env, fork.id)),
        texts(&[
            (Role::User, "First"),
            (Role::Assistant, "One"),
            (Role::User, "Second"),
            (Role::Assistant, "Two"),
        ])
    );
    assert_eq!(transcript(&env, origin), before);
    assert_eq!(original.mutation_version, version);
    let summary = listed(&env, fork.id).await;
    assert_eq!(summary.parent, Some(origin));
    assert!(!summary.unread, "the person made the fork, so she saw it");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_sent_to_a_fork_continues_from_the_copied_transcript() {
    let server = TestServer::start().await;
    for text in ["One", "Two", "In the fork"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let origin = thread_with(&env, &["First", "Second"]).await;
    let before = transcript(&env, origin);

    let (fork, sent) = env
        .runtime
        .send_to_fork(origin, Prompt::text("Try another way"))
        .await
        .unwrap();
    let Sent::Started(handle) = sent else {
        panic!("the fork had no open turn");
    };
    assert_eq!(handle.thread(), fork.id);
    finish(handle).await;

    let asked = common::without_checkout_path(&server.requests().last().unwrap().json());
    assert_eq!(
        told_isolated(&asked),
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "First" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "One" }] },
            { "role": "user", "content": [{ "type": "text", "text": "Second" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Two" }] },
            { "role": "user", "content": [{ "type": "text", "text": "Try another way" }] },
        ])
    );
    assert_eq!(
        shape(&transcript(&env, fork.id)).last().unwrap(),
        &(Role::Assistant, "In the fork".to_owned())
    );
    assert_eq!(transcript(&env, origin), before);
    assert_eq!(listed(&env, fork.id).await.parent, Some(origin));
}

#[tokio::test(flavor = "multi_thread")]
async fn start_review_opens_a_fork_that_walks_through_the_changes() {
    let server = TestServer::start().await;
    for text in ["Done", "Here is the walkthrough"] {
        server.reply(answer(text));
    }
    let env = Env::new(&server).await;
    let origin = thread_with(&env, &["Change the parser"]).await;
    let before = transcript(&env, origin);

    let (review, sent) = env.runtime.start_review(origin).await.unwrap();
    let handle = sent.started().expect("the fork has no open turn");
    assert_eq!(handle.thread(), review.id);
    finish(handle).await;

    let asked = common::without_checkout_path(&server.requests().last().unwrap().json());
    assert_eq!(
        told_isolated(&asked),
        json!([
            { "role": "user", "content": [{ "type": "text", "text": "Change the parser" }] },
            { "role": "assistant", "content": [{ "type": "text", "text": "Done" }] },
            { "role": "user", "content": [{ "type": "text", "text": REVIEW_PROMPT }] },
        ])
    );
    assert!(REVIEW_PROMPT.contains("Walk through the changes"));
    assert_eq!(transcript(&env, origin), before);
    assert_eq!(listed(&env, review.id).await.parent, Some(origin));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_a_running_thread_takes_only_the_finished_turns() {
    let server = TestServer::start().await;
    server.reply(answer("One"));
    server.reply(hanging("Still"));
    let env = Env::new(&server).await;
    let origin = thread_with(&env, &["First"]).await;
    let mut running = env
        .runtime
        .prompt_thread(origin, Prompt::text("Second"))
        .await
        .unwrap()
        .started()
        .unwrap();
    loop {
        let event = next(&mut running)
            .await
            .expect("the turn closed before streaming text");
        if matches!(event, TurnEvent::Text { .. }) {
            break;
        }
    }
    let open = transcript(&env, origin);
    let open_prompt = open.turns[1].messages[0].id;

    let refused = env
        .runtime
        .fork_thread(origin, Some(open_prompt))
        .await
        .unwrap_err();
    assert!(
        matches!(
            refused,
            RuntimeError::Db(DbError::MessageNotForkable { .. })
        ),
        "{refused:?}"
    );
    let fork = env.runtime.fork_thread(origin, None).await.unwrap();
    assert_eq!(
        shape(&transcript(&env, fork.id)),
        texts(&[(Role::User, "First"), (Role::Assistant, "One")])
    );
    running.cancel();
    finish(running).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_deletes_its_forks() {
    let server = TestServer::start().await;
    server.reply(answer("One"));
    let env = Env::new(&server).await;
    let origin = thread_with(&env, &["First"]).await;
    let fork = env.runtime.fork_thread(origin, None).await.unwrap();

    env.runtime.delete_thread(origin).await.unwrap();

    assert!(matches!(
        env.other_connection().thread(fork.id),
        Err(DbError::NotFound { .. })
    ));
}
