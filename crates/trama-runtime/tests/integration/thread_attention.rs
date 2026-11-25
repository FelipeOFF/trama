//! What the list of threads tells the person besides running and failed (L18, #138): the turn
//! that waits for the usage limit, with the time it resumes alone, and the thread with a turn that
//! ended after the person last opened it (Thread não lida).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::anthropic::{api_error, message_end, message_start, text_block};
use common::{Env, Reply, START, TestServer, finish, heard as until, next};
use trama_core::{ThreadId, ThreadStatus};
use trama_runtime::{InstanceEvent, Prompt, Runtime, ThreadSummary, TurnEvent, WaitingOn};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

async fn summary(runtime: &Runtime, thread: ThreadId) -> ThreadSummary {
    runtime
        .workspace_threads()
        .await
        .unwrap()
        .into_iter()
        .flat_map(|project| project.threads)
        .find(|summary| summary.thread.id == thread)
        .expect("the thread is listed")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_waiting_for_the_usage_limit_shows_when_it_resumes_and_resumes_alone() {
    let server = TestServer::start().await;
    server.reply(api_error(429, "rate_limit_error", "usage limit").header("retry-after", "3600"));
    server.reply(answer("Back."));
    let env = Env::with(&server, |options| {
        options.with_resume_check(Duration::from_millis(10))
    })
    .await;
    let mut events = env.runtime.subscribe();

    let mut handle = env.start("Hi").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let Some(TurnEvent::Waiting { resume_at }) = next(&mut handle).await else {
        panic!("the turn did not wait for the limit");
    };
    let waiting = until(&mut events, |event| {
        matches!(event, InstanceEvent::TurnWaiting { .. })
    })
    .await;
    let listed = summary(&env.runtime, thread).await;

    assert_eq!(
        waiting,
        InstanceEvent::TurnWaiting {
            thread,
            turn,
            resume_at
        }
    );
    assert!(resume_at.as_millis() > START.as_millis());
    assert_eq!(listed.status, ThreadStatus::Running);
    assert_eq!(listed.waiting_on, Some(WaitingOn::UsageLimit { resume_at }));

    env.clock.advance(resume_at.as_millis() - START.as_millis());
    let resumed = until(&mut events, |event| {
        matches!(event, InstanceEvent::TurnResumed { .. })
    })
    .await;
    finish(handle).await;

    assert_eq!(resumed, InstanceEvent::TurnResumed { thread, turn });
    let listed = summary(&env.runtime, thread).await;
    assert_eq!(listed.status, ThreadStatus::Idle);
    assert_eq!(listed.waiting_on, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_ends_after_the_person_opened_the_thread_leaves_it_unread_until_opened() {
    let server = TestServer::start().await;
    server.reply(answer("One."));
    server.reply(answer("Two."));
    let env = Env::new(&server).await;
    let mut events = env.runtime.subscribe();

    let (_, outcome) = finish(env.start("First").await).await;
    let thread = outcome.turn.thread_id;
    assert!(summary(&env.runtime, thread).await.unread);

    env.runtime.mark_thread_opened(thread).await.unwrap();
    assert_eq!(
        until(&mut events, |event| {
            matches!(event, InstanceEvent::ThreadOpened { .. })
        })
        .await,
        InstanceEvent::ThreadOpened { thread }
    );
    assert!(!summary(&env.runtime, thread).await.unread);
    let workspace = env
        .runtime
        .existing_workspace(env.project())
        .await
        .unwrap()
        .unwrap()
        .workspace
        .id;
    assert!(!env.runtime.threads(workspace).await.unwrap()[0].unread);

    let sent = env
        .runtime
        .prompt_thread(thread, Prompt::text("Second"))
        .await
        .unwrap();
    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("the prompt did not open a turn");
    };
    let (_, second) = finish(handle).await;

    assert!(summary(&env.runtime, thread).await.unread);
    // A delayed read write for the earlier transcript must not see the second turn.
    env.runtime
        .mark_thread_seen(thread, Some(outcome.turn.id))
        .await
        .unwrap();
    assert!(summary(&env.runtime, thread).await.unread);

    env.runtime
        .mark_thread_seen(thread, Some(second.turn.id))
        .await
        .unwrap();
    env.runtime.mark_thread_seen(thread, None).await.unwrap();
    assert!(!summary(&env.runtime, thread).await.unread);
}
