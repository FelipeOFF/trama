//! The mentions of a thread and of Trama's help (#173), as the reference's `@` picker: the prompt
//! keeps the link, `[title](trama://thread/<id>)` or `[Trama](trama://skill/trama-help)`, and
//! nothing is attached to it. The agent reads a mentioned thread with the `read_thread` tool, a
//! page at a time and with the secrets redacted, and loads the built-in `trama-help` skill to
//! answer how to use Trama.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId};
use trama_runtime::{documentation_mention, thread_mention};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A reply in which the model calls the tool with the input.
fn calling(id: &str, name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, id, name, input)
            + &message_end("tool_use", 5),
    )
}

/// A thread that asked the prompt and got the answer.
async fn answered(env: &Env, server: &TestServer, prompt: &str, reply: &str) -> ThreadId {
    server.reply(answer(reply));
    let handle = env.start(prompt).await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// The blocks of the person's first message in the thread.
async fn sent(env: &Env, thread: ThreadId) -> Vec<ContentBlock> {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript.turns[0]
        .messages
        .iter()
        .find(|message| message.role == trama_core::Role::User)
        .unwrap()
        .content
        .clone()
}

/// The result of the call with the id in the thread, and whether it failed.
async fn result(env: &Env, thread: ThreadId, id: &str) -> (String, bool) {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .find_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } if tool_use_id == id => Some((content.clone(), *is_error)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the call {id} has no result"))
}

/// The names of the tools the first request offered.
fn offered(server: &TestServer) -> Vec<String> {
    let body = server
        .requests()
        .iter()
        .map(common::Recorded::json)
        .find(|body| body["tools"].is_array())
        .unwrap();
    body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap().to_owned())
        .collect()
}

/// Runs a turn in the thread in which the model calls `read_thread` with the input.
async fn read(
    env: &Env,
    server: &TestServer,
    prompt: &str,
    input: &Value,
) -> (ThreadId, String, bool) {
    server.reply(calling("read", "read_thread", input));
    server.reply(answer("Read it."));
    let handle = env.start(prompt).await;
    let thread = handle.thread();
    finish(handle).await;
    let (content, failed) = result(env, thread, "read").await;
    (thread, content, failed)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mentioned_thread_goes_as_a_link_and_the_agent_reads_it_with_read_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let earlier = answered(&env, &server, "Check the build", "The build is green.").await;
    let mention = thread_mention(earlier, "Check [the] build");

    let (thread, content, failed) = read(
        &env,
        &server,
        &format!("Continue {mention}"),
        &json!({ "thread_id": earlier.to_string() }),
    )
    .await;

    assert_eq!(
        mention,
        format!("[Check \\[the\\] build](trama://thread/{earlier})")
    );
    assert_eq!(
        sent(&env, thread).await,
        [ContentBlock::Text {
            text: format!("Continue {mention}")
        }]
    );
    assert!(offered(&server).contains(&"read_thread".to_owned()));
    assert!(!failed, "{content}");
    assert!(content.starts_with("# Thread \""), "{content}");
    assert!(
        content
            .lines()
            .next()
            .unwrap()
            .ends_with(&format!("({earlier})"))
    );
    assert!(content.contains("USER: Check the build"), "{content}");
    assert!(content.contains("AGENT: The build is green."), "{content}");
    assert!(content.ends_with("[Page 1 of 1.]"), "{content}");
}

#[tokio::test(flavor = "multi_thread")]
async fn read_thread_pages_a_long_thread_and_refuses_a_page_past_the_end() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let long = "a line of the long answer\n".repeat(1500);
    let earlier = answered(&env, &server, "Write a lot", &long).await;
    let id = earlier.to_string();

    let (_, first, _) = read(&env, &server, "Read it", &json!({ "thread_id": id })).await;
    let (_, second, _) = read(
        &env,
        &server,
        "Read on",
        &json!({ "thread_id": id, "page": 2 }),
    )
    .await;
    let (_, past, past_failed) = read(
        &env,
        &server,
        "Read past",
        &json!({ "thread_id": id, "page": 9 }),
    )
    .await;

    assert!(first.contains("USER: Write a lot"), "{first}");
    assert!(
        first.ends_with(&format!(
            "[Page 1 of 3. Read the next page with {{\"thread_id\": \"{id}\", \"page\": 2}}.]"
        )),
        "{}",
        &first[first.len() - 200..]
    );
    assert!(second.contains("a line of the long answer"));
    assert!(!second.contains("USER: Write a lot"));
    assert!(second.ends_with(&format!(
        "[Page 2 of 3. Read the next page with {{\"thread_id\": \"{id}\", \"page\": 3}}.]"
    )));
    assert!(past_failed);
    assert_eq!(
        past,
        format!("The thread `{id}` has 3 pages; page 9 does not exist.")
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn read_thread_redacts_secrets_and_names_a_missing_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let secret = "acme_123456";
    std::fs::write(
        env.runtime.instance().settings(),
        json!({ "redaction": { "patterns": [{ "type": "acme", "regex": "acme_[0-9]+" }] } })
            .to_string(),
    )
    .unwrap();
    let earlier = answered(&env, &server, "Keep the token", &format!("Token: {secret}")).await;
    let missing = ThreadId::new();

    let (_, content, failed) = read(
        &env,
        &server,
        "Read it",
        &json!({ "thread_id": earlier.to_string() }),
    )
    .await;
    let (_, gone, gone_failed) = read(
        &env,
        &server,
        "Read the other",
        &json!({ "thread_id": missing.to_string() }),
    )
    .await;
    let (_, invalid, invalid_failed) = read(
        &env,
        &server,
        "Read nothing",
        &json!({ "thread_id": "abc" }),
    )
    .await;

    assert!(!failed);
    assert!(!content.contains(secret), "{content}");
    assert!(content.contains("[redacted:acme]"), "{content}");
    assert!(gone_failed);
    assert_eq!(gone, format!("There is no thread `{missing}`."));
    assert!(invalid_failed);
    assert_eq!(
        invalid,
        "`abc` is not a thread id; use the id of a `trama://thread/<id>` link."
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn read_thread_redacts_a_historical_match_across_a_page_boundary() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let secret = format!("historic_{}_", "x".repeat(16 * 1024));
    let earlier = answered(&env, &server, "Save the value", &secret).await;
    std::fs::write(
        env.runtime.instance().settings(),
        json!({ "redaction": { "patterns": [{ "type": "historic", "regex": "historic_x+_" }] } })
            .to_string(),
    )
    .unwrap();

    let (_, content, failed) = read(
        &env,
        &server,
        "Read it",
        &json!({ "thread_id": earlier.to_string() }),
    )
    .await;

    assert!(!failed);
    assert!(content.contains("[redacted:historic]"));
    assert!(!content.contains("historic_x"));
    assert!(content.ends_with("[Page 1 of 1.]"));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_about_using_trama_points_to_the_trama_help_skill() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mention = documentation_mention();
    server.reply(calling("help", "skill", &json!({ "name": "trama-help" })));
    server.reply(answer("Use the settings."));

    let handle = env
        .start(&format!("{mention} How do I change the theme?"))
        .await;
    let thread = handle.thread();
    finish(handle).await;

    assert_eq!(mention, "[Trama](trama://skill/trama-help)");
    assert_eq!(
        sent(&env, thread).await,
        [ContentBlock::Text {
            text: format!("{mention} How do I change the theme?")
        }]
    );
    assert!(
        server
            .requests()
            .iter()
            .any(|request| request.json()["system"]
                .to_string()
                .contains("<name>trama-help</name>")),
        "the system prompt lists the built-in skill"
    );
    let (loaded, failed) = result(&env, thread, "help").await;
    assert!(!failed, "{loaded}");
    for part in ["## Trama product guide", "# Trama", "trama_settings"] {
        assert!(loaded.contains(part), "missing {part}");
    }
    assert!(!loaded.contains("The skill's folder is"));
}
