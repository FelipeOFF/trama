//! What the thread's context menu keeps through the runtime (#143, L32): pin and bookmark, the
//! thread marked unread by hand, the title renamed or generated again, the merge indicator the
//! person clears, and the delete of a thread without a project, which takes its folder along
//! (L45).

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::sync::Arc;

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Piece, Reply, TestServer, finish, heard as until};
use tokio::sync::Notify;
use tokio::sync::broadcast::error::TryRecvError;
use trama_core::{MergeIndicator, ThreadId};
use trama_runtime::{InstanceEvent, Prompt, Runtime, ThreadSummary};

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
async fn pin_and_bookmark_stay_with_the_thread_until_taken_back() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "Hi").await;
    let mut events = env.runtime.subscribe();
    let listed = summary(&env.runtime, thread).await;
    assert!(!listed.pinned && !listed.bookmarked);

    env.runtime.set_thread_pinned(thread, true).await.unwrap();
    assert_eq!(
        until(&mut events, |event| matches!(
            event,
            InstanceEvent::ThreadChanged { .. }
        ))
        .await,
        InstanceEvent::ThreadChanged { thread }
    );
    env.runtime
        .set_thread_bookmarked(thread, true)
        .await
        .unwrap();

    // Another process sees what this one kept.
    let other = env.other_runtime(&server, |options| options).await;
    let listed = summary(&other, thread).await;
    assert!(listed.pinned && listed.bookmarked);

    env.runtime.set_thread_pinned(thread, false).await.unwrap();
    let listed = summary(&env.runtime, thread).await;
    assert!(!listed.pinned && listed.bookmarked);
    env.runtime
        .set_thread_bookmarked(thread, false)
        .await
        .unwrap();
    assert!(!summary(&env.runtime, thread).await.bookmarked);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_marked_unread_stays_unread_until_the_person_opens_it() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    let env = Env::new(&server).await;
    let thread = answered(&env, "Hi").await;
    env.runtime.mark_thread_opened(thread).await.unwrap();
    let empty = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    assert!(!summary(&env.runtime, thread).await.unread);

    env.runtime.mark_thread_unread(thread).await.unwrap();
    env.runtime.mark_thread_unread(empty).await.unwrap();

    assert!(summary(&env.runtime, thread).await.unread);
    assert!(summary(&env.runtime, empty).await.unread);
    let last = env.runtime.transcript(thread).await.unwrap().turns[0]
        .turn
        .id;
    env.runtime
        .mark_thread_view_updated(thread, Some(last))
        .await
        .unwrap();
    assert!(summary(&env.runtime, thread).await.unread);
    env.runtime
        .mark_thread_seen(thread, Some(last))
        .await
        .unwrap();
    env.runtime.mark_thread_seen(empty, None).await.unwrap();
    assert!(!summary(&env.runtime, thread).await.unread);
    assert!(!summary(&env.runtime, empty).await.unread);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_actions_of_a_list_mark_or_unpin_its_threads_in_one_write() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let mut threads = Vec::new();
    for _ in 0..3 {
        let thread = env
            .runtime
            .create_thread_without_project()
            .await
            .unwrap()
            .id;
        env.runtime.mark_thread_opened(thread).await.unwrap();
        env.runtime.set_thread_pinned(thread, true).await.unwrap();
        threads.push(thread);
    }
    let (listed, kept) = (threads[..2].to_vec(), threads[2]);
    let mut events = env.runtime.subscribe();

    // "Mark All as Unread" of a project, as the reference's section actions.
    env.runtime
        .mark_threads_unread(vec![listed[0], listed[1], listed[0]])
        .await
        .unwrap();
    for thread in &listed {
        assert!(summary(&env.runtime, *thread).await.unread);
        assert_eq!(
            events.try_recv().unwrap(),
            InstanceEvent::ThreadChanged { thread: *thread }
        );
    }
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
    assert!(!summary(&env.runtime, kept).await.unread);

    // "Unpin All" of the Pinned section.
    env.runtime
        .set_threads_pinned(listed.clone(), false)
        .await
        .unwrap();
    for thread in &listed {
        assert!(!summary(&env.runtime, *thread).await.pinned);
        assert_eq!(
            events.try_recv().unwrap(),
            InstanceEvent::ThreadChanged { thread: *thread }
        );
    }
    assert!(summary(&env.runtime, kept).await.pinned);

    // A thread that does not exist refuses the whole list, and nothing changes.
    let unknown = vec![kept, ThreadId::new()];
    assert!(
        env.runtime
            .mark_threads_unread(unknown.clone())
            .await
            .is_err()
    );
    assert!(
        env.runtime
            .set_threads_pinned(unknown, false)
            .await
            .is_err()
    );
    let listed = summary(&env.runtime, kept).await;
    assert!(!listed.unread && listed.pinned);
    assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
}

#[tokio::test(flavor = "multi_thread")]
async fn rename_gives_the_thread_the_title_and_a_blank_one_leaves_it_untitled() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;
    let mut events = env.runtime.subscribe();

    env.runtime
        .rename_thread(thread, "  Port the parser  ".to_owned())
        .await
        .unwrap();

    assert_eq!(
        until(&mut events, |event| matches!(
            event,
            InstanceEvent::ThreadChanged { .. }
        ))
        .await,
        InstanceEvent::ThreadChanged { thread }
    );
    assert_eq!(
        summary(&env.runtime, thread).await.thread.title.as_deref(),
        Some("Port the parser")
    );
    env.runtime
        .rename_thread(thread, "   ".to_owned())
        .await
        .unwrap();
    assert_eq!(summary(&env.runtime, thread).await.thread.title, None);
}

/// The reply of the title request with this title.
fn generated(title: &str) -> Reply {
    let json = serde_json::json!({ "title": title, "summary": "", "keywords": [], "intents": [] });
    Reply::sse(
        message_start("msg_t", 40)
            + &text_block(0, &[&json.to_string()])
            + &message_end("end_turn", 30),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn regenerate_title_asks_the_model_for_a_new_title_and_keeps_it() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.side_reply(generated("Say hello"));
    let env = Env::new(&server).await;
    let thread = answered(&env, "Hi").await;
    env.runtime.wait_titles().await;
    assert_eq!(
        summary(&env.runtime, thread).await.thread.title.as_deref(),
        Some("Say hello")
    );
    server.side_reply(generated("Greet the agent"));

    let title = env.runtime.regenerate_thread_title(thread).await.unwrap();

    assert_eq!(title, "Greet the agent");
    assert_eq!(
        summary(&env.runtime, thread).await.thread.title.as_deref(),
        Some("Greet the agent")
    );
    assert_eq!(server.side_requests().len(), 2);
    let request = server.side_requests()[1].json();
    assert_eq!(request["model"], "claude-opus-5-5");
    let asked = request["messages"][0]["content"][0]["text"]
        .as_str()
        .unwrap();
    assert!(asked.contains("USER: Hi"), "{asked}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_manual_title_wins_over_a_request_already_in_flight() {
    let server = TestServer::start().await;
    server.reply(answer("Done."));
    server.side_reply(generated("Say hello"));
    let env = Env::new(&server).await;
    let thread = answered(&env, "Hi").await;
    env.runtime.wait_titles().await;

    let release = Arc::new(Notify::new());
    let mut reply = generated("Old suggestion");
    reply.body.insert(0, Piece::Wait(Arc::clone(&release)));
    server.side_reply(reply);
    let runtime = env.runtime.clone();
    let generating = tokio::spawn(async move { runtime.regenerate_thread_title(thread).await });
    common::wait_until("the second title request", async || {
        (server.side_requests().len() >= 2).then_some(())
    })
    .await;

    env.runtime
        .rename_thread(thread, "Manual title".to_owned())
        .await
        .unwrap();
    release.notify_one();
    assert!(matches!(
        generating.await.unwrap(),
        Err(trama_runtime::RuntimeError::TitleNotGenerated { .. })
    ));
    assert_eq!(
        summary(&env.runtime, thread).await.thread.title.as_deref(),
        Some("Manual title")
    );
    assert!(env.runtime.thread_metadata(thread).await.unwrap().is_some());

    server.side_reply(generated("New suggestion"));
    assert_eq!(
        env.runtime.regenerate_thread_title(thread).await.unwrap(),
        "New suggestion"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_without_turns_has_no_title_to_regenerate() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap()
        .id;

    let refused = env.runtime.regenerate_thread_title(thread).await;

    assert!(
        matches!(refused, Err(trama_runtime::RuntimeError::TitleNotGenerated { thread: t, .. }) if t == thread),
        "{refused:?}"
    );
    assert!(server.side_requests().is_empty());
    assert_eq!(summary(&env.runtime, thread).await.thread.title, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_merge_leaves_its_indicator_on_the_thread_until_the_person_clears_it() {
    let scene = crate::isolation::Scene::new(crate::isolation::isolated()).await;
    std::fs::write(scene.project().join("a.txt"), "one\n").unwrap();
    scene
        .server
        .reply(crate::isolation::editing("a.txt", "one\n", "two\n"));
    scene.server.reply(crate::isolation::done());
    let (thread, _) = scene.run(Prompt::text("change a.txt")).await;
    assert_eq!(summary(&scene.env.runtime, thread).await.merge, None);

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(!report.incomplete(), "{report:?}");
    assert_eq!(
        summary(&scene.env.runtime, thread).await.merge,
        Some(MergeIndicator::Merged)
    );
    scene
        .env
        .runtime
        .clear_merge_indicators(thread)
        .await
        .unwrap();
    assert_eq!(summary(&scene.env.runtime, thread).await.merge, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_incomplete_merge_shows_as_failed() {
    let scene = crate::isolation::Scene::new(crate::isolation::isolated()).await;
    crate::isolation::repository(&scene.project());
    scene
        .server
        .reply(crate::isolation::editing("a.txt", "um\n", "dois\n"));
    scene.server.reply(crate::isolation::done());
    let (thread, _) = scene.run(Prompt::text("change a.txt")).await;

    let report = scene.env.runtime.merge_thread(thread).await.unwrap();

    assert!(report.incomplete(), "{report:?}");
    assert_eq!(
        summary(&scene.env.runtime, thread).await.merge,
        Some(MergeIndicator::Failed)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_without_a_project_takes_its_folder_and_hidden_workspace() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = env.runtime.create_thread_without_project().await.unwrap();
    let folder = env.runtime.thread_checkout(thread.id).await.unwrap().root;
    std::fs::write(folder.join("notes.md"), "kept until deleted\n").unwrap();
    let kept = env.runtime.create_thread_without_project().await.unwrap();

    env.runtime.delete_thread(thread.id).await.unwrap();

    assert!(!folder.exists());
    let db = env.other_connection();
    assert!(matches!(
        db.workspace(thread.workspace_id),
        Err(trama_db::DbError::NotFound { .. })
    ));
    assert!(matches!(
        db.checkout(thread.checkout_id),
        Err(trama_db::DbError::NotFound { .. })
    ));
    let listed = env.runtime.instance_threads().await.unwrap();
    let left: Vec<_> = listed
        .threads
        .iter()
        .map(|summary| summary.thread.id)
        .collect();
    assert_eq!(left, [kept.id]);
    assert!(
        env.runtime
            .thread_checkout(kept.id)
            .await
            .unwrap()
            .root
            .is_dir()
    );
}
