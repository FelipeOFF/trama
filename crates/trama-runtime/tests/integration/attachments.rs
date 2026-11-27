//! The texts attached to a message (L46), such as a large paste: the runtime keeps each among the
//! thread's files, the model gets its `attachment://<id>/<name>` URI in place of the text and
//! reads it on demand with `read_file`, as in the reference, and a fork keeps them.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{Attachment, ContentBlock, ThreadId};
use trama_runtime::{Prompt, Sent, TurnHandle};

const LOG: &str = "line one\nline two\nline three";

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A reply in which the model calls the tool, `(id, name, input)`.
fn calling(id: &str, name: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, id, name, input)
            + &message_end("tool_use", 5),
    )
}

fn started(sent: Sent) -> TurnHandle {
    match sent {
        Sent::Started(handle) => handle,
        Sent::Queued(_) => panic!("the prompt went to the queue"),
    }
}

fn with_log() -> Prompt {
    Prompt::new(vec![
        ContentBlock::Text {
            text: "See the log".to_owned(),
        },
        ContentBlock::Attachment(Attachment::new("pasted-text.txt", LOG)),
    ])
}

/// A thread whose first prompt attaches the log.
async fn thread_with_log(env: &Env, server: &TestServer) -> ThreadId {
    server.reply(answer("Hi."));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    server.reply(answer("Got it."));
    finish(started(
        env.runtime.prompt_thread(thread, with_log()).await.unwrap(),
    ))
    .await;
    thread
}

/// The attachment the thread recorded.
async fn recorded(env: &Env, thread: ThreadId) -> Attachment {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .find_map(|block| match block {
            ContentBlock::Attachment(attachment) => Some(attachment.clone()),
            _ => None,
        })
        .unwrap()
}

/// The text blocks of every message the last request with messages carried.
fn sent_texts(server: &TestServer) -> Vec<String> {
    let requests = server.requests();
    let body = requests
        .iter()
        .rev()
        .map(common::Recorded::json)
        .find(|body| body["messages"].is_array())
        .unwrap();
    common::messages(&body)
        .iter()
        .flat_map(|message| message["content"].as_array().cloned().unwrap_or_default())
        .filter_map(|block| block["text"].as_str().map(str::to_owned))
        .collect()
}

/// The result of the call with the id, from the thread's transcript.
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

/// Runs a turn in which the model reads the path with `read_file`.
async fn read(env: &Env, server: &TestServer, thread: ThreadId, path: &str) -> (String, bool) {
    server.reply(calling("read", "read_file", &json!({ "path": path })));
    server.reply(answer("Read."));
    finish(started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Read it"))
            .await
            .unwrap(),
    ))
    .await;
    result(env, thread, "read").await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_gets_the_attachment_uri_in_place_of_the_text() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;

    let thread = thread_with_log(&env, &server).await;

    let attachment = recorded(&env, thread).await;
    assert_eq!(attachment.text, LOG);
    let uri = attachment.uri().unwrap();
    assert!(uri.starts_with("attachment://"), "{uri}");
    assert!(uri.ends_with("/pasted-text.txt"), "{uri}");
    let texts = sent_texts(&server);
    let reference = texts
        .iter()
        .find(|text| text.starts_with("<attachment "))
        .unwrap();
    assert!(reference.contains(&uri), "{reference}");
    assert!(reference.contains("lines=\"3\""), "{reference}");
    assert!(
        !texts.iter().any(|text| text.contains("line two")),
        "{texts:?}"
    );
    let kept = env
        .runtime
        .instance()
        .thread_files(thread)
        .join("attachments")
        .join(&attachment.id)
        .join("pasted-text.txt");
    assert_eq!(std::fs::read_to_string(kept).unwrap(), LOG);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_paste_is_redacted_before_it_is_kept_on_disk() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let pattern = "acme_[0-9]+";
    let secret = "acme_123456";
    std::fs::write(
        env.runtime.instance().settings(),
        json!({ "redaction": { "patterns": [{ "type": "acme", "regex": pattern }] } }).to_string(),
    )
    .unwrap();
    server.reply(answer("Hi."));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    server.reply(answer("Got it."));
    let paste = Prompt::new(vec![ContentBlock::Attachment(Attachment::new(
        format!("{secret}.txt"),
        format!("Token: {secret}"),
    ))]);
    finish(started(
        env.runtime.prompt_thread(thread, paste).await.unwrap(),
    ))
    .await;

    let attachment = recorded(&env, thread).await;
    let kept = env
        .runtime
        .instance()
        .thread_files(thread)
        .join("attachments")
        .join(&attachment.id)
        .join(&attachment.name);
    assert!(!attachment.name.contains(secret));
    assert!(!attachment.text.contains(secret));
    assert_eq!(std::fs::read_to_string(kept).unwrap(), attachment.text);
    let (read, failed) = read(&env, &server, thread, &attachment.uri().unwrap()).await;
    assert!(!failed);
    assert!(read.contains("[redacted:acme]"));
    assert!(!read.contains(secret));
}

#[tokio::test(flavor = "multi_thread")]
async fn read_file_reads_the_attachment_by_its_uri_with_line_ranges() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread_with_log(&env, &server).await;
    let uri = recorded(&env, thread).await.uri().unwrap();

    let (whole, failed) = read(&env, &server, thread, &uri).await;

    assert!(!failed, "{whole}");
    assert!(whole.contains("line one"), "{whole}");
    assert!(whole.contains("line three"), "{whole}");
    server.reply(calling(
        "range",
        "read_file",
        &json!({ "path": uri, "start_line": 2, "end_line": 2 }),
    ));
    server.reply(answer("Read."));
    finish(started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Only the second line"))
            .await
            .unwrap(),
    ))
    .await;
    let (range, failed) = result(&env, thread, "range").await;
    assert!(!failed, "{range}");
    assert!(range.contains("line two"), "{range}");
    assert!(!range.contains("line one"), "{range}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attachment_uri_that_the_thread_does_not_have_is_refused() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread_with_log(&env, &server).await;
    let other = std::fs::canonicalize(env.dir.path())
        .unwrap()
        .join("outside.txt");
    std::fs::write(&other, "kept outside").unwrap();

    let (unknown, failed) = read(
        &env,
        &server,
        thread,
        "attachment://0123456789abcdef/pasted-text.txt",
    )
    .await;

    assert!(failed, "{unknown}");
    assert!(
        unknown.contains("not an attachment of this thread"),
        "{unknown}"
    );
    let escape = format!("attachment://00/../../../../{}", other.display());
    server.reply(calling("escape", "read_file", &json!({ "path": escape })));
    server.reply(answer("No."));
    finish(started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Again"))
            .await
            .unwrap(),
    ))
    .await;
    let (escaped, failed) = result(&env, thread, "escape").await;
    assert!(failed, "{escaped}");
    assert!(!escaped.contains("kept outside"), "{escaped}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_reads_the_attachments_of_its_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread_with_log(&env, &server).await;
    let uri = recorded(&env, thread).await.uri().unwrap();

    let fork = env.runtime.fork_thread(thread, None).await.unwrap();

    let (read, failed) = read(&env, &server, fork.id, &uri).await;
    assert!(!failed, "{read}");
    assert!(read.contains("line two"), "{read}");
}
