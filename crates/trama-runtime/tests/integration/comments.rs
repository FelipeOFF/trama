//! Comments on the transcript (#177): the person's comments on excerpts of the conversation reach
//! the model as `<comments>` groups with the next message, the system prompt explains how to
//! answer them in a `<comment-reply>` block, and the reply joins the comment's chain, which the
//! thread keeps when it is opened again. A message takes every comment the person left unsent
//! (#196), a message of comments alone opens a turn, and a turn the person interrupts before the
//! agent answers gives its prompt and its comments back.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use std::sync::Arc;

use common::server::Piece;
use common::{Env, Reply, TestServer, finish, next, wait_until};
use tokio::sync::Notify;
use trama_core::{
    CommentEntry, CommentGroup, Comments, ContentBlock, MessageId, Role, ThreadId, TurnState,
};
use trama_runtime::{Prompt, Sent, TurnEvent, TurnHandle};

const REPLY: &str =
    "Sure.\n<comment-reply>\n<quote>the mat</quote>\nIt is the red one.\n</comment-reply>";

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

fn started(sent: Sent) -> TurnHandle {
    match sent {
        Sent::Started(handle) => handle,
        Sent::Queued(_) => panic!("the prompt went to the queue"),
    }
}

/// A thread whose agent said "The cat sat on the mat.", and that message's id.
async fn thread_with_answer(env: &Env, server: &TestServer) -> (ThreadId, MessageId) {
    server.reply(answer("The cat sat on the mat."));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    let transcript = env.runtime.transcript(thread).await.unwrap();
    let message = transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .find(|message| message.role == Role::Assistant)
        .unwrap()
        .id;
    (thread, message)
}

fn comment_on(message: MessageId) -> CommentGroup {
    CommentGroup {
        id: None,
        message,
        offset: 15,
        before: "The cat sat on ".to_owned(),
        quote: "the mat".to_owned(),
        after: ".".to_owned(),
        comments: vec![CommentEntry::new("Felipe", "Which mat?")],
        file: None,
    }
}

fn with_comment(message: MessageId) -> Prompt {
    Prompt::new(vec![ContentBlock::Comments(Comments {
        groups: vec![comment_on(message)],
    })])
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

#[tokio::test(flavor = "multi_thread")]
async fn the_model_reads_a_comment_as_a_comments_group_with_its_quote_and_author() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;

    server.reply(answer("Noted."));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_comment(message))
            .await
            .unwrap(),
    ))
    .await;

    let texts = sent_texts(&server);
    let comments = texts
        .iter()
        .find(|text| text.starts_with("<comments>"))
        .unwrap_or_else(|| panic!("no <comments> group among {texts:#?}"));
    assert_eq!(
        comments,
        "<comments>\n  <context>The cat sat on <quote>the mat</quote>.</context>\n  \
         <comment from=\"Felipe\">Which mat?</comment>\n</comments>"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_tells_the_agent_how_to_answer_a_comment() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;

    let _ = thread_with_answer(&env, &server).await;

    let body = server.requests().last().unwrap().json();
    let system = common::system_text(&body).unwrap();
    assert!(system.contains("## Comments and replies"), "{system}");
    assert!(system.contains("<comment-reply>"), "{system}");
    assert!(system.contains("<comment from="), "{system}");
    // Comments on files and on the diff (#208).
    assert!(system.contains("<file>"), "{system}");
    assert!(system.contains("<reply-with>"), "{system}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agents_comment_reply_joins_the_chain_of_the_comment() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;

    server.reply(answer(REPLY));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_comment(message))
            .await
            .unwrap(),
    ))
    .await;

    let threads = env.runtime.comment_threads(thread).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].group, comment_on(message));
    let replies: Vec<&str> = threads[0]
        .replies
        .iter()
        .map(|reply| reply.text.as_str())
        .collect();
    assert_eq!(replies, ["It is the red one."]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_comments_and_their_replies_come_back_when_the_thread_is_opened_again() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;
    server.reply(answer(REPLY));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_comment(message))
            .await
            .unwrap(),
    ))
    .await;

    let reopened = env.other_runtime(&server, |options| options).await;

    let threads = reopened.comment_threads(thread).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].group, comment_on(message));
    assert_eq!(threads[0].replies.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_a_comment_to_a_fork_opens_the_fork_with_the_chain() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;

    server.reply(answer(REPLY));
    let (fork, sent) = env
        .runtime
        .send_to_fork(thread, with_comment(message))
        .await
        .unwrap();
    finish(started(sent)).await;

    let threads = env.runtime.comment_threads(fork.id).await.unwrap();
    assert_eq!(threads.len(), 1);
    assert_ne!(threads[0].group.message, message);
    let copied = env.runtime.transcript(fork.id).await.unwrap();
    assert!(
        copied
            .turns
            .iter()
            .flat_map(|turn| &turn.messages)
            .any(|message| {
                message.id == threads[0].group.message && message.role == Role::Assistant
            })
    );
    assert_eq!(threads[0].group.comments, comment_on(message).comments);
    assert_eq!(threads[0].replies.len(), 1);
    assert!(
        env.runtime
            .comment_threads(thread)
            .await
            .unwrap()
            .is_empty(),
        "the comment went to the fork only"
    );

    let second_fork = env.runtime.fork_thread(fork.id, None).await.unwrap();
    let copies = env.runtime.comment_threads(second_fork.id).await.unwrap();
    let copied = env.runtime.transcript(second_fork.id).await.unwrap();
    assert_ne!(copies[0].group.message, threads[0].group.message);
    assert!(
        copied
            .turns
            .iter()
            .flat_map(|turn| &turn.messages)
            .any(|message| {
                message.id == copies[0].group.message && message.role == Role::Assistant
            })
    );
    assert_eq!(copies[0].chain(), threads[0].chain());
}

/// A comment on another excerpt of the answer, "The cat".
fn comment_on_the_cat(message: MessageId, text: &str) -> CommentGroup {
    CommentGroup {
        offset: 0,
        before: String::new(),
        quote: "The cat".to_owned(),
        after: " sat on the mat.".to_owned(),
        comments: vec![CommentEntry::new("Felipe", text)],
        ..comment_on(message)
    }
}

/// The person's text with every comment she left unsent, as the composer sends them (#196).
fn with_comments(text: &str, groups: Vec<CommentGroup>) -> Prompt {
    Prompt::new(commented(text, groups))
}

fn commented(text: &str, groups: Vec<CommentGroup>) -> Vec<ContentBlock> {
    let mut content = Vec::new();
    if !text.is_empty() {
        content.push(ContentBlock::Text {
            text: text.to_owned(),
        });
    }
    content.push(ContentBlock::Comments(Comments { groups }));
    content
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_reads_every_pending_comment_with_the_message() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;
    let groups = vec![
        comment_on_the_cat(message, "Which cat?"),
        comment_on(message),
        comment_on_the_cat(message, "Is it black?"),
    ];

    server.reply(answer("Noted."));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_comments("And the dog?", groups.clone()))
            .await
            .unwrap(),
    ))
    .await;

    let texts = sent_texts(&server);
    assert!(
        texts.iter().any(|text| text == "And the dog?"),
        "{texts:#?}"
    );
    let comments = texts
        .iter()
        .find(|text| text.starts_with("<comments>"))
        .unwrap_or_else(|| panic!("no <comments> group among {texts:#?}"));
    assert_eq!(comments.matches("<comments>").count(), 3, "{comments}");
    for said in ["Which cat?", "Which mat?", "Is it black?"] {
        assert!(comments.contains(&format!("<comment from=\"Felipe\">{said}</comment>")));
    }
    let threads = env.runtime.comment_threads(thread).await.unwrap();
    assert_eq!(threads.len(), 3);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_of_comments_alone_opens_a_turn_the_model_reads() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;
    let groups = vec![
        comment_on(message),
        comment_on_the_cat(message, "Which cat?"),
    ];

    server.reply(answer("Noted."));
    finish(started(
        env.runtime
            .prompt_thread(thread, with_comments("", groups))
            .await
            .unwrap(),
    ))
    .await;

    let transcript = env.runtime.transcript(thread).await.unwrap();
    let last = transcript.turns.last().unwrap();
    assert_eq!(
        last.turn.state,
        TurnState::Completed {
            stop: trama_core::StopReason::EndTurn
        }
    );
    let texts = sent_texts(&server);
    let comments = texts
        .iter()
        .find(|text| text.starts_with("<comments>"))
        .unwrap();
    assert_eq!(comments.matches("<comments>").count(), 2, "{comments}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_interrupted_before_the_answer_gives_its_comments_back_as_pending() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;
    let earlier = comment_on_the_cat(message, "Still unsent");
    env.runtime
        .set_pending_comments(thread, vec![earlier.clone()])
        .await
        .unwrap();
    let release = Arc::new(Notify::new());
    let mut held = answer("Too late.");
    held.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.reply(held);
    let asked = server.requests().len();

    let handle = started(
        env.runtime
            .prompt_thread(
                thread,
                with_comments("And the dog?", vec![comment_on(message)]),
            )
            .await
            .unwrap(),
    );
    let turn = handle.turn();
    wait_until("the request of the turn", async || {
        (server.requests().len() > asked).then_some(())
    })
    .await;
    handle.cancel();
    let outcome = handle.outcome().await.unwrap();
    release.notify_waiters();
    assert_eq!(outcome.turn.state, TurnState::Cancelled);

    let content = env
        .runtime
        .withdraw_unanswered_turn(thread, turn)
        .await
        .unwrap();

    assert_eq!(
        content,
        Some(commented("And the dog?", vec![comment_on(message)]))
    );
    assert_eq!(env.runtime.transcript(thread).await.unwrap().turns.len(), 1);
    assert_eq!(
        env.runtime.pending_comments(thread).await.unwrap(),
        [earlier, comment_on(message)]
    );
    assert!(
        env.runtime
            .comment_threads(thread)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_the_agent_answered_stays_when_interrupted() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;
    let release = Arc::new(Notify::new());
    let mut reply = Reply::sse(message_start("msg_partial", 10) + &text_block(0, &["Partial"]));
    reply.body.push(Piece::Wait(Arc::clone(&release)));
    server.reply(reply);
    let mut handle = started(
        env.runtime
            .prompt_thread(
                thread,
                with_comments("And the dog?", vec![comment_on(message)]),
            )
            .await
            .unwrap(),
    );
    let turn = handle.turn();
    loop {
        if matches!(
            next(&mut handle)
                .await
                .expect("the partial reply is streamed"),
            TurnEvent::Text { .. }
        ) {
            break;
        }
    }
    handle.cancel();
    let outcome = handle.outcome().await.unwrap();
    release.notify_waiters();
    assert_eq!(outcome.turn.state, TurnState::Cancelled);

    let content = env
        .runtime
        .withdraw_unanswered_turn(thread, turn)
        .await
        .unwrap();

    assert_eq!(content, None);
    let transcript = env.runtime.transcript(thread).await.unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert!(transcript.turns[1].messages.iter().any(|message| {
        message.role == Role::Assistant
            && message.content.contains(&ContentBlock::Text {
                text: "Partial".to_owned(),
            })
    }));
    assert!(
        env.runtime
            .pending_comments(thread)
            .await
            .unwrap()
            .is_empty()
    );
}

/// A comment on `run()` in line 2 of `src/main.rs`, as the file tab makes it (#208).
fn comment_on_the_file(message: MessageId) -> CommentGroup {
    let text = "fn main() {\n    run();\n}\n";
    let start = text.find("run()").unwrap();
    let (excerpt, quote) =
        trama_core::FileExcerpt::of_file("/work/cortex", "src/main.rs", text, start..start + 5);
    CommentGroup {
        before: String::new(),
        after: String::new(),
        quote,
        file: Some(excerpt),
        ..comment_on(message)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_reads_a_comment_on_a_file_with_its_numbered_line_and_the_reply_joins_its_chain()
{
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let (thread, message) = thread_with_answer(&env, &server).await;

    server.reply(answer(
        "<comment-reply>\n<file>src/main.rs</file>\n<quote>run()</quote>\nIt starts.\n</comment-reply>",
    ));
    finish(started(
        env.runtime
            .prompt_thread(
                thread,
                Prompt::new(vec![ContentBlock::Comments(Comments {
                    groups: vec![comment_on_the_file(message)],
                })]),
            )
            .await
            .unwrap(),
    ))
    .await;

    let texts = sent_texts(&server);
    let comments = texts
        .iter()
        .find(|text| text.starts_with("<comments>"))
        .unwrap_or_else(|| panic!("no <comments> group among {texts:#?}"));
    assert!(comments.contains("<file>src/main.rs</file>"), "{comments}");
    assert!(
        comments.contains("Captured selection: 2:5 to 2:10"),
        "{comments}"
    );
    assert!(
        comments.contains("\n     2     <quote>run()</quote>;\n"),
        "{comments}"
    );
    assert!(comments.contains("<reply-with>"), "{comments}");
    assert!(
        comments.contains("<comment from=\"Felipe\">Which mat?</comment>"),
        "{comments}"
    );

    let chains = env.runtime.comment_threads(thread).await.unwrap();
    assert_eq!(chains.len(), 1);
    assert_eq!(chains[0].replies.len(), 1);
    assert_eq!(chains[0].replies[0].text, "It starts.");
}
