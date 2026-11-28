//! What the sidebar's groupings and orders read from the runtime (#144, L20): the manual order the
//! person drags, kept for every process, the time of the last response, and the archived threads,
//! which the grouping by state lists under "Archive".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{
    api_error, block_start, delta, error_event, message_end, message_start, text_block,
};
use common::{Ending, Env, Reply, TestServer, finish, heard as until};
use serde_json::json;
use trama_core::{ThreadId, TurnState};
use trama_runtime::{InstanceEvent, Runtime, Sent, ThreadSummary, TurnHandle, TurnOutcome};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

async fn summary(runtime: &Runtime, thread: ThreadId) -> ThreadSummary {
    let listed = runtime.instance_threads().await.unwrap();
    listed
        .projects
        .into_iter()
        .flat_map(|project| project.threads)
        .chain(listed.threads)
        .find(|summary| summary.thread.id == thread)
        .expect("the thread is listed")
}

async fn answered(env: &Env, prompt: &str) -> ThreadId {
    let (_, outcome) = finish(env.start(prompt).await).await;
    outcome.turn.thread_id
}

#[tokio::test(flavor = "multi_thread")]
async fn the_order_the_person_drags_stays_with_the_threads_for_every_process() {
    let server = TestServer::start().await;
    for _ in 0..3 {
        server.reply(answer("Done."));
    }
    let env = Env::new(&server).await;
    let first = answered(&env, "One").await;
    let second = answered(&env, "Two").await;
    let third = answered(&env, "Three").await;
    assert_eq!(summary(&env.runtime, first).await.manual_position, None);
    let mut events = env.runtime.subscribe();

    assert!(
        env.runtime
            .set_thread_order([first, ThreadId::new()], vec![first], Vec::new())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(summary(&env.runtime, first).await.manual_position, None);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    assert!(
        env.runtime
            .set_thread_order(
                [third, first],
                vec![third, first, second],
                vec![second, first]
            )
            .await
            .unwrap()
            .is_some()
    );

    until(&mut events, |event| {
        matches!(event, InstanceEvent::ThreadOrderChanged)
    })
    .await;
    let other = env.other_runtime(&server, |options| options).await;
    let positions = [
        summary(&other, third).await.manual_position,
        summary(&other, first).await.manual_position,
        summary(&other, second).await.manual_position,
    ];
    assert_eq!(positions, [Some(0), Some(1), Some(2)]);
    assert_eq!(summary(&other, second).await.pinned_position, Some(0));
    assert_eq!(summary(&other, first).await.pinned_position, Some(1));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    // Dragging again moves only what the person moved.
    env.runtime
        .set_thread_order([first, third], vec![first, third], Vec::new())
        .await
        .unwrap();
    assert_eq!(summary(&env.runtime, first).await.manual_position, Some(0));
    assert_eq!(summary(&env.runtime, third).await.manual_position, Some(1));
    assert_eq!(summary(&env.runtime, second).await.manual_position, Some(2));

    // A thread temporarily absent from the list keeps its position. A different thread deleted
    // since the sidebar read its snapshot does not prevent a drop between surviving threads.
    env.runtime
        .set_thread_order(
            [second, first],
            vec![second, ThreadId::new(), first],
            Vec::new(),
        )
        .await
        .unwrap();
    assert_eq!(summary(&env.runtime, second).await.manual_position, Some(0));
    assert_eq!(summary(&env.runtime, third).await.manual_position, Some(1));
    assert_eq!(summary(&env.runtime, first).await.manual_position, Some(3));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_tells_when_its_last_response_came() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let answered = answered(&env, "Hi").await;
    let silent = env.runtime.create_thread_without_project().await.unwrap();

    let listed = summary(&env.runtime, answered).await;
    assert!(
        listed
            .last_response_at
            .is_some_and(|at| at >= listed.thread.created_at)
    );
    assert_eq!(
        summary(&env.runtime, silent.id).await.last_response_at,
        None
    );
}

async fn prompted(env: &Env, thread: ThreadId) -> TurnHandle {
    let prompt = trama_runtime::Prompt::text("Again");
    let Sent::Started(handle) = env.runtime.prompt_thread(thread, prompt).await.unwrap() else {
        panic!("the prompt did not open a turn");
    };
    handle
}

async fn ended(handle: TurnHandle) -> TurnOutcome {
    finish(handle).await.1
}

/// Waits for the provider to receive `count` requests.
async fn received(server: &TestServer, count: usize) {
    tokio::time::timeout(common::PATIENCE, async {
        while server.requests().len() < count {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the provider did not receive the requests in time");
}

/// L50: only a turn the agent answered moves the time of the last response; a turn that failed or
/// was cancelled before any reply does not.
#[tokio::test(flavor = "multi_thread")]
async fn only_a_turn_with_a_reply_moves_the_last_response() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.reply(api_error(400, "invalid_request_error", "refused"));
    server.reply(Reply::sse(message_start("msg_2", 12)).ending(Ending::Hang));
    server.reply(Reply::sse(
        message_start("empty", 12) + &message_end("end_turn", 0),
    ));
    server.reply(Reply::sse(
        message_start("msg_3", 12)
            + &block_start(0, json!({ "type": "text", "text": "" }))
            + &delta(0, json!({ "type": "text_delta", "text": "Half" }))
            + &error_event("invalid_request_error", "cut"),
    ));
    let env = Env::new(&server).await;
    let (_, first) = finish(env.start("Hi").await).await;
    let thread = first.turn.thread_id;
    let answered_at = summary(&env.runtime, thread).await.last_response_at;
    assert!(answered_at.is_some());

    env.clock.advance(60_000);
    let failed = ended(prompted(&env, thread).await).await;
    assert!(matches!(failed.turn.state, TurnState::Failed { .. }));
    env.clock.advance(60_000);
    let cancelling = prompted(&env, thread).await;
    received(&server, 3).await;
    cancelling.cancel();
    let cancelled = ended(cancelling).await;
    assert_eq!(cancelled.turn.state, TurnState::Cancelled);
    env.clock.advance(60_000);
    let empty = ended(prompted(&env, thread).await).await;
    assert!(matches!(empty.turn.state, TurnState::Completed { .. }));
    assert_eq!(
        summary(&env.runtime, thread).await.last_response_at,
        answered_at
    );

    // A turn that failed after part of the reply came back was answered.
    env.clock.advance(60_000);
    let partial = ended(prompted(&env, thread).await).await;
    assert!(matches!(partial.turn.state, TurnState::Failed { .. }));
    let moved = summary(&env.runtime, thread).await.last_response_at;
    assert!(moved.zip(answered_at).is_some_and(|(moved, at)| moved > at));
}

#[tokio::test(flavor = "multi_thread")]
async fn archived_threads_are_listed_apart_from_the_visible_ones() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let kept = answered(&env, "Keep").await;
    let archived = answered(&env, "Archive").await;

    env.runtime.archive_thread(archived).await.unwrap();

    let (visible, listed) = env.runtime.instance_threads_with_archive().await.unwrap();
    let ids: Vec<_> = listed
        .projects
        .iter()
        .flat_map(|project| &project.threads)
        .map(|summary| (summary.thread.id, summary.thread.archived))
        .collect();
    assert_eq!(ids, [(archived, true)]);
    assert!(listed.threads.is_empty());
    let ids: Vec<_> = visible
        .projects
        .iter()
        .flat_map(|project| &project.threads)
        .map(|summary| summary.thread.id)
        .collect();
    assert_eq!(ids, [kept]);
}
