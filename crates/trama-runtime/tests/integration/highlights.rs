//! The Destaques of a thread (#149, L34): the person marks an excerpt of the conversation, with an
//! optional note, and finds it again later. The runtime keeps them for every process of the
//! instance, tells every reader of the instance when they change, and lets them go with the
//! messages they were taken from.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, heard as until};
use trama_core::{MessageId, Role, ThreadId};
use trama_db::DbError;
use trama_runtime::{InstanceEvent, NewHighlight, Prompt, Runtime, RuntimeError};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

async fn answered(env: &Env, prompt: &str) -> ThreadId {
    let (_, outcome) = finish(env.start(prompt).await).await;
    outcome.turn.thread_id
}

/// The messages of the thread with the role, in order.
async fn messages(runtime: &Runtime, thread: ThreadId, role: Role) -> Vec<MessageId> {
    runtime
        .transcript(thread)
        .await
        .unwrap()
        .turns
        .into_iter()
        .flat_map(|record| record.messages)
        .filter(|message| message.role == role)
        .map(|message| message.id)
        .collect()
}

fn excerpt(message: MessageId, excerpt: &str, offset: usize, note: Option<&str>) -> NewHighlight {
    NewHighlight {
        message,
        excerpt: excerpt.to_owned(),
        offset,
        note: note.map(str::to_owned),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_highlight_with_or_without_a_note_stays_with_the_thread_until_deleted() {
    let server = TestServer::start().await;
    server.reply(answer("The parser reads one token at a time."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "How does the parser work?").await;
    let reply = messages(&env.runtime, thread, Role::Assistant).await[0];
    let mut events = env.runtime.subscribe();

    let plain = env
        .runtime
        .add_highlight(thread, excerpt(reply, "one token", 16, None))
        .await
        .unwrap();
    assert_eq!(
        until(&mut events, |event| matches!(
            event,
            InstanceEvent::HighlightsChanged { .. }
        ))
        .await,
        InstanceEvent::HighlightsChanged { thread }
    );
    let noted = env
        .runtime
        .add_highlight(
            thread,
            excerpt(reply, "The parser", 0, Some("  Check the lexer too.  ")),
        )
        .await
        .unwrap();
    assert_eq!(
        until(&mut events, |event| matches!(
            event,
            InstanceEvent::HighlightsChanged { .. }
        ))
        .await,
        InstanceEvent::HighlightsChanged { thread }
    );

    assert_eq!(plain.excerpt, "one token");
    assert_eq!(plain.message, reply);
    assert_eq!(plain.offset, 16);
    assert_eq!(plain.note, None);
    assert_eq!(noted.note.as_deref(), Some("Check the lexer too."));
    // Another process of the instance reads them, the newest first, as the reference's panel.
    let other = env.other_runtime(&server, |options| options).await;
    assert_eq!(
        other.highlights(thread).await.unwrap(),
        [noted.clone(), plain.clone()]
    );

    assert!(
        env.runtime
            .delete_highlight(thread, plain.id)
            .await
            .unwrap()
    );
    until(&mut events, |event| {
        *event == InstanceEvent::HighlightsChanged { thread }
    })
    .await;
    assert_eq!(other.highlights(thread).await.unwrap(), [noted]);
    assert!(
        !env.runtime
            .delete_highlight(thread, plain.id)
            .await
            .unwrap()
    );
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_highlight_obeys_redaction_settings_when_a_runtime_reopens_the_thread() {
    let server = TestServer::start().await;
    server.reply(answer("A sample response."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "First").await;
    let reply = messages(&env.runtime, thread, Role::Assistant).await[0];
    std::fs::write(
        env.runtime.instance().settings(),
        r#"{"redaction":{"patterns":[{"type":"sample","regex":"sample_[0-9]+"}]}}"#,
    )
    .unwrap();
    let other = env.other_runtime(&server, |options| options).await;

    let added = other
        .add_highlight(
            thread,
            excerpt(reply, "sample_1234", 2, Some("Note sample_5678")),
        )
        .await
        .unwrap();

    assert_eq!(added.excerpt, "[redacted:sample]");
    assert_eq!(added.note.as_deref(), Some("Note [redacted:sample]"));
    assert_eq!(env.runtime.highlights(thread).await.unwrap(), [added]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_blank_note_is_no_note_and_a_blank_excerpt_or_a_foreign_message_is_refused() {
    let server = TestServer::start().await;
    server.reply(answer("First answer."));
    server.reply(answer("Second answer."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "First").await;
    let other_thread = answered(&env, "Second").await;
    let reply = messages(&env.runtime, thread, Role::Assistant).await[0];
    let foreign = messages(&env.runtime, other_thread, Role::Assistant).await[0];

    let blank_note = env
        .runtime
        .add_highlight(thread, excerpt(reply, "First", 0, Some("   ")))
        .await
        .unwrap();
    let blank = env
        .runtime
        .add_highlight(thread, excerpt(reply, " \n ", 0, None))
        .await;
    let elsewhere = env
        .runtime
        .add_highlight(thread, excerpt(foreign, "Second", 0, None))
        .await;

    assert_eq!(blank_note.note, None);
    assert!(
        matches!(blank, Err(RuntimeError::Db(DbError::EmptyHighlight))),
        "{blank:?}"
    );
    assert!(
        matches!(elsewhere, Err(RuntimeError::Db(DbError::NotFound { .. }))),
        "{elsewhere:?}"
    );
    assert_eq!(env.runtime.highlights(thread).await.unwrap(), [blank_note]);
    assert!(
        env.runtime
            .highlights(other_thread)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_edit_takes_the_highlights_of_the_removed_messages_and_a_delete_takes_them_all() {
    let server = TestServer::start().await;
    server.reply(answer("One."));
    server.reply(answer("Two."));
    server.reply(answer("Two again."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "First").await;
    finish(
        env.runtime
            .prompt_thread(thread, Prompt::text("Second"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;
    let replies = messages(&env.runtime, thread, Role::Assistant).await;
    let kept = env
        .runtime
        .add_highlight(thread, excerpt(replies[0], "One", 0, None))
        .await
        .unwrap();
    env.runtime
        .add_highlight(
            thread,
            excerpt(replies[1], "Two", 0, Some("Gone with the edit")),
        )
        .await
        .unwrap();
    let second_prompt = env.runtime.transcript(thread).await.unwrap().turns[1].messages[0].id;

    let edited = env
        .runtime
        .edit_message(thread, second_prompt, Prompt::text("Second, edited"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(edited).await;

    assert_eq!(env.runtime.highlights(thread).await.unwrap(), [kept]);
    env.runtime.delete_thread(thread).await.unwrap();
    assert!(env.runtime.highlights(thread).await.unwrap().is_empty());
}
