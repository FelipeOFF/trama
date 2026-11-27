//! What the sidebar's groupings and orders read from the runtime (#144, L20): the manual order the
//! person drags, kept for every process, the time of the last response, and the archived threads,
//! which the grouping by state lists under "Archive".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, heard as until};
use trama_core::ThreadId;
use trama_runtime::{InstanceEvent, Runtime, ThreadSummary};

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
            .set_thread_order(vec![first], vec![ThreadId::new()])
            .await
            .is_err()
    );
    assert_eq!(summary(&env.runtime, first).await.manual_position, None);
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));

    env.runtime
        .set_thread_order(vec![third, first, second], vec![second, first])
        .await
        .unwrap();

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
        .set_thread_order(vec![first, third], Vec::new())
        .await
        .unwrap();
    assert_eq!(summary(&env.runtime, first).await.manual_position, Some(0));
    assert_eq!(summary(&env.runtime, third).await.manual_position, Some(1));
    assert_eq!(summary(&env.runtime, second).await.manual_position, Some(2));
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
