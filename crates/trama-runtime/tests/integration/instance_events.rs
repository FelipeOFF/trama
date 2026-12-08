//! The instance event channel (#136): every subscriber of the runtime hears about the threads
//! and turns this process creates, changes, runs, archives and deletes.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::sync::Arc;

use common::anthropic::{api_error, message_end, message_start, text_block};
use common::{Env, PATIENCE, Piece, Reply, TestServer, finish};
use serde_json::json;
use tokio::sync::{Notify, broadcast};
use trama_core::{ThreadId, ThreadStatus};
use trama_runtime::InstanceEvent;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Reads the subscriber's events until one matches, and returns every event read up to it.
async fn until(
    events: &mut broadcast::Receiver<InstanceEvent>,
    matches: impl Fn(&InstanceEvent) -> bool + Send + Sync,
) -> Vec<InstanceEvent> {
    tokio::time::timeout(PATIENCE, async {
        let mut read = Vec::new();
        loop {
            let event = events.recv().await.expect("the channel stays open");
            let found = matches(&event);
            read.push(event);
            if found {
                return read;
            }
        }
    })
    .await
    .expect("the expected event did not come in time")
}

fn status(thread: ThreadId, status: ThreadStatus) -> impl Fn(&InstanceEvent) -> bool + Send + Sync {
    move |event| *event == InstanceEvent::StatusChanged { thread, status }
}

#[tokio::test(flavor = "multi_thread")]
async fn every_subscriber_hears_the_new_thread_and_its_turn_start_and_end() {
    let server = TestServer::start().await;
    let release = Arc::new(Notify::new());
    let mut held = answer("Done.");
    held.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.reply(held);
    let env = Env::new(&server).await;
    let mut first = env.runtime.subscribe();
    let mut second = env.runtime.subscribe();

    let handle = env.start("Check the build").await;
    let (thread, turn) = (handle.thread(), handle.turn());
    let workspace = env
        .runtime
        .existing_workspace(env.project())
        .await
        .unwrap()
        .unwrap()
        .workspace
        .id;

    for events in [&mut first, &mut second] {
        let started = until(events, status(thread, ThreadStatus::Running)).await;
        assert_eq!(
            started,
            [
                InstanceEvent::ThreadCreated { thread, workspace },
                InstanceEvent::TurnStarted { thread, turn },
                InstanceEvent::StatusChanged {
                    thread,
                    status: ThreadStatus::Running
                },
            ]
        );
        let base = until(events, |event| {
            *event == InstanceEvent::TurnBaseChanged { thread }
        })
        .await;
        assert_eq!(base, [InstanceEvent::TurnBaseChanged { thread }]);
    }
    let checkout = env.other_connection().thread(thread).unwrap().checkout_id;
    let base = env
        .runtime
        .before_last_turn(thread, checkout)
        .await
        .unwrap();
    assert_eq!(base.map(|version| version.turn), Some(turn));
    release.notify_one();
    finish(handle).await;

    for events in [&mut first, &mut second] {
        let ended = until(events, status(thread, ThreadStatus::Idle)).await;
        assert_eq!(
            ended,
            [
                InstanceEvent::TurnEnded { thread, turn },
                InstanceEvent::StatusChanged {
                    thread,
                    status: ThreadStatus::Idle
                },
            ]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_that_fails_leaves_the_thread_failed_for_every_subscriber() {
    let server = TestServer::start().await;
    server.reply(api_error(400, "invalid_request_error", "bad request"));
    let env = Env::new(&server).await;
    let mut first = env.runtime.subscribe();
    let mut second = env.runtime.subscribe();

    let handle = env.start("Break it").await;
    let thread = handle.thread();
    finish(handle).await;

    for events in [&mut first, &mut second] {
        let read = until(events, status(thread, ThreadStatus::Failed)).await;
        assert!(
            read.iter().any(
                |event| matches!(event, InstanceEvent::TurnEnded { thread: t, .. } if *t == thread)
            ),
            "{read:?}"
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_generated_title_changes_the_thread_for_every_subscriber() {
    let server = TestServer::start().await;
    server.reply(answer("Sure."));
    let env = Env::new(&server).await;
    server.side_reply(Reply::sse(
        message_start("msg_t", 40)
            + &text_block(
                0,
                &[&json!({
                    "title": "Migrate the database",
                    "summary": "The person wants a new database.",
                    "keywords": ["database"],
                    "intents": ["migrate"],
                })
                .to_string()],
            )
            + &message_end("end_turn", 30),
    ));
    let mut first = env.runtime.subscribe();
    let mut second = env.runtime.subscribe();

    let handle = env.start("Migrate the database").await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_titles().await;

    for events in [&mut first, &mut second] {
        until(events, |event| {
            *event == InstanceEvent::ThreadChanged { thread }
        })
        .await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn archiving_and_deleting_a_thread_reach_every_subscriber() {
    let server = TestServer::start().await;
    server.reply(answer("One."));
    server.reply(answer("Two."));
    let env = Env::new(&server).await;
    let archived = {
        let handle = env.start("One").await;
        let thread = handle.thread();
        finish(handle).await;
        thread
    };
    let deleted = {
        let handle = env.start("Two").await;
        let thread = handle.thread();
        finish(handle).await;
        thread
    };
    let mut first = env.runtime.subscribe();
    let mut second = env.runtime.subscribe();

    env.runtime.archive_thread(archived).await.unwrap();
    env.runtime.delete_thread(deleted).await.unwrap();

    for events in [&mut first, &mut second] {
        let read = until(events, |event| {
            *event == InstanceEvent::ThreadDeleted { thread: deleted }
        })
        .await;
        assert_eq!(
            read,
            [
                InstanceEvent::ThreadArchived { thread: archived },
                InstanceEvent::ThreadDeleted { thread: deleted },
            ]
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_runtime_lists_every_workspace_of_the_instance() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let other = env.dir.path().join("other");
    std::fs::create_dir(&other).unwrap();
    let first = env.runtime.open_workspace(env.project()).await.unwrap();
    env.clock.advance(1_000);
    let second = env.runtime.open_workspace(&other).await.unwrap();

    let listed: Vec<_> = env
        .runtime
        .workspaces()
        .await
        .unwrap()
        .into_iter()
        .map(|workspace| workspace.id)
        .collect();

    assert_eq!(
        listed,
        [second.opened.workspace.id, first.opened.workspace.id]
    );
}
