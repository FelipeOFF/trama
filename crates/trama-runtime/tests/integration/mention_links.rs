//! The mentions of a thread and of Trama's documentation (#173), as the reference's `@` picker:
//! the prompt keeps the link, `[title](trama://thread/<id>)` or `[Trama](trama://docs)`, and the
//! runtime attaches what it points to, the thread's conversation or Trama's documentation, which
//! the model reads on demand by the attachment's URI (L46).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use trama_core::{Attachment, ContentBlock, ThreadId};
use trama_runtime::{Prompt, documentation_mention, thread_mention};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// A thread that asked to check the build and got an answer.
async fn answered(env: &Env, server: &TestServer) -> ThreadId {
    server.reply(answer("The build is green."));
    let handle = env.start("Check the build").await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// The attachments and the texts of the person's first message in the thread.
async fn sent(env: &Env, thread: ThreadId) -> (Vec<Attachment>, Vec<String>) {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let message = transcript.turns[0]
        .messages
        .iter()
        .find(|message| message.role == trama_core::Role::User)
        .unwrap();
    let mut attachments = Vec::new();
    let mut texts = Vec::new();
    for block in &message.content {
        match block {
            ContentBlock::Attachment(attachment) => attachments.push(attachment.clone()),
            ContentBlock::Text { text } => texts.push(text.clone()),
            _ => {}
        }
    }
    (attachments, texts)
}

/// Whether the last request with messages carried the text.
fn asked(server: &TestServer, text: &str) -> bool {
    server
        .requests()
        .iter()
        .rev()
        .map(common::Recorded::json)
        .find(|body| body["messages"].is_array())
        .is_some_and(|body| body["messages"].to_string().contains(text))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_mentioned_thread_reaches_the_agent_as_an_attachment_of_its_conversation() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let earlier = answered(&env, &server).await;

    server.reply(answer("Continuing."));
    let mention = thread_mention(earlier, "Check [the] build");
    let handle = env.start(&format!("Continue {mention}")).await;
    let thread = handle.thread();
    finish(handle).await;

    assert_eq!(
        mention,
        format!("[Check \\[the\\] build](trama://thread/{earlier})")
    );
    let (attachments, texts) = sent(&env, thread).await;
    assert_eq!(texts, [format!("Continue {mention}")]);
    let [attachment] = attachments.as_slice() else {
        panic!("one attachment: {attachments:?}");
    };
    assert_eq!(attachment.name, format!("thread-{earlier}.md"));
    assert!(
        attachment.text.contains("USER: Check the build")
            && attachment.text.contains("AGENT: The build is green."),
        "{}",
        attachment.text
    );
    assert!(attachment.text.contains(&earlier.to_string()));
    assert!(asked(&server, &attachment.uri().unwrap()));
    assert!(!asked(&server, "The build is green."));
}

#[tokio::test(flavor = "multi_thread")]
async fn ask_about_using_trama_attaches_the_documentation() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;

    server.reply(answer("Use the settings."));
    let mention = documentation_mention();
    let handle = env
        .start(&format!("{mention} How do I change the theme?"))
        .await;
    let thread = handle.thread();
    finish(handle).await;

    assert_eq!(mention, "[Trama](trama://docs)");
    let (attachments, _) = sent(&env, thread).await;
    let [attachment] = attachments.as_slice() else {
        panic!("one attachment: {attachments:?}");
    };
    assert_eq!(attachment.name, "trama-documentation.md");
    for part in [
        "# README.md",
        "# Trama",
        "# docs/settings.md",
        "thread_layout",
    ] {
        assert!(attachment.text.contains(part), "missing {part}");
    }
    assert!(asked(&server, &attachment.uri().unwrap()));
}

#[tokio::test(flavor = "multi_thread")]
async fn mentioned_threads_stay_in_prompt_order_without_duplicates_and_a_missing_one_is_noted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let earlier = answered(&env, &server).await;
    server.reply(answer("The test passed."));
    let later = env.start("Run the test").await;
    let other = later.thread();
    finish(later).await;
    let missing = ThreadId::new();

    server.reply(answer("Done."));
    let text = format!(
        "{} and {} and {} and {}",
        thread_mention(other, "Other"),
        thread_mention(earlier, "One"),
        thread_mention(earlier, "Again"),
        thread_mention(missing, "Gone"),
    );
    let handle = env.start(&text).await;
    let thread = handle.thread();
    finish(handle).await;

    let (attachments, texts) = sent(&env, thread).await;
    assert_eq!(
        attachments.iter().map(|a| &a.name).collect::<Vec<_>>(),
        [
            &format!("thread-{other}.md"),
            &format!("thread-{earlier}.md")
        ]
    );
    assert!(attachments[0].text.contains("AGENT: The test passed."));
    assert!(attachments[1].text.contains("AGENT: The build is green."));
    assert_eq!(
        texts,
        [
            text,
            format!("The thread `{missing}` that the person mentioned does not exist.")
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn editing_a_mention_with_its_attachment_does_not_copy_the_attachment() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let earlier = answered(&env, &server).await;
    let mention = thread_mention(earlier, "Build");
    let documentation = documentation_mention();
    server.reply(answer("Done."));
    let handle = env.start(&format!("{mention} {documentation}")).await;
    let thread = handle.thread();
    finish(handle).await;
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let original = transcript.turns[0]
        .messages
        .iter()
        .find(|message| message.role == trama_core::Role::User)
        .unwrap();
    let (before, _) = sent(&env, thread).await;
    let mut content = vec![ContentBlock::Text {
        text: format!("Read {mention} and {documentation}"),
    }];
    content.extend(before.iter().cloned().map(ContentBlock::Attachment));
    server.reply(answer("Revised."));

    let handle = env
        .runtime
        .edit_message(thread, original.id, Prompt::new(content))
        .await
        .unwrap();
    finish(handle).await;

    let (after, _) = sent(&env, thread).await;
    assert_eq!(after, before);
}
