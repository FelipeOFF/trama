//! "New Thread in" a project (#156): the thread is born empty in the project, with no copy and no
//! branch, and its isolated checkout is born with its first turn, as a new thread's.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::Notify;
use trama_core::{CheckoutId, Clock, TurnState, WorkspaceId};
use trama_runtime::{CheckoutMode, InstanceEvent, Prompt, TurnEvent};

use crate::common::{PATIENCE, Piece, TestServer, default_catalog, finish, heard};
use crate::isolation::{Scene, done, git, isolated, repository};

async fn wait_for(ready: impl Fn() -> bool + Send) {
    tokio::time::timeout(PATIENCE, async move {
        while !ready() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the expected condition did not arrive");
}

fn notices(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::IsolationNotice { notice } => Some(notice.clone()),
            _ => None,
        })
        .collect()
}

/// The project's workspace and its checkout at the root.
async fn project(scene: &Scene) -> (WorkspaceId, CheckoutId) {
    let opened = scene
        .env
        .runtime
        .open_workspace(scene.project())
        .await
        .unwrap()
        .opened;
    (opened.workspace.id, opened.checkout.id)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_thread_in_a_project_makes_no_copy_and_no_branch() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    let (workspace, checkout) = project(&scene).await;
    let mut events = scene.env.runtime.subscribe();

    let thread = scene.env.runtime.create_thread(workspace).await.unwrap();

    assert_eq!(thread.workspace_id, workspace);
    assert_eq!(thread.checkout_id, checkout);
    assert_eq!(thread.title, None);
    assert_eq!(
        heard(&mut events, |event| matches!(
            event,
            InstanceEvent::ThreadCreated { .. }
        ))
        .await,
        InstanceEvent::ThreadCreated {
            thread: thread.id,
            workspace,
        }
    );
    assert_eq!(
        scene.env.runtime.thread_isolation(thread.id).await.unwrap(),
        None
    );
    assert!(!scene.own(thread.id).exists());
    let branches = git(
        &scene.project(),
        &["branch", "--list", "--format=%(refname:short)", "trama/*"],
    );
    assert_eq!(branches.trim(), "");
    let listed = scene.env.runtime.instance_threads().await.unwrap();
    assert_eq!(listed.projects.len(), 1);
    let threads: Vec<_> = listed.projects[0]
        .threads
        .iter()
        .map(|summary| summary.thread.id)
        .collect();
    assert_eq!(threads, [thread.id]);
    assert!(listed.threads.is_empty());
    assert_eq!(
        scene
            .env
            .runtime
            .thread_checkout(thread.id)
            .await
            .unwrap()
            .root,
        scene.project()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_turn_of_the_empty_thread_gives_it_its_isolated_checkout() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    let (workspace, _) = project(&scene).await;
    let thread = scene.env.runtime.create_thread(workspace).await.unwrap();
    scene.server.reply(done());
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .prompt_thread(thread.id, Prompt::text("fix the parser"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (events, _) = finish(handle).await;

    let copy = scene.copy(thread.id).await;
    assert_eq!(copy, scene.own(thread.id).join("projeto"));
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(
        branch.trim(),
        "trama/fix-the-parser",
        "the copy takes its name from the first prompt, as a new thread's"
    );
    assert!(
        notices(&events)
            .iter()
            .any(|notice| notice.contains("checkout isolado em")),
        "{events:?}"
    );

    let handle = scene
        .env
        .runtime
        .prompt_thread(thread.id, Prompt::text("and the lexer"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (events, _) = finish(handle).await;

    assert_eq!(scene.copy(thread.id).await, copy);
    assert!(
        !notices(&events)
            .iter()
            .any(|notice| notice.contains("checkout isolado em")),
        "the second turn keeps the copy: {events:?}"
    );
    let branches = git(
        &scene.project(),
        &["branch", "--list", "--format=%(refname:short)", "trama/*"],
    );
    assert_eq!(branches.trim(), "trama/fix-the-parser");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_local_the_first_turn_of_the_empty_thread_works_in_the_project() {
    let scene = Scene::new(serde_json::json!({})).await;
    repository(&scene.project());
    let (workspace, _) = project(&scene).await;
    let thread = scene.env.runtime.create_thread(workspace).await.unwrap();
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .send_now(thread.id, Prompt::text("fix the parser"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    assert_eq!(
        scene.env.runtime.thread_isolation(thread.id).await.unwrap(),
        None
    );
    assert!(!scene.own(thread.id).exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn sending_now_the_first_prompt_also_isolates_the_empty_thread() {
    let scene = Scene::new(isolated()).await;
    repository(&scene.project());
    let (workspace, _) = project(&scene).await;
    let thread = scene.env.runtime.create_thread(workspace).await.unwrap();
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .send_now(thread.id, Prompt::text("fix the parser"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(handle).await;

    let copy = scene.copy(thread.id).await;
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(branch.trim(), "trama/fix-the-parser");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_prepared_while_the_thread_was_empty_cannot_isolate_a_later_turn() {
    let scene = Scene::new(serde_json::json!({})).await;
    repository(&scene.project());
    let (workspace, _) = project(&scene).await;

    for send_now in [false, true] {
        let thread = scene.env.runtime.create_thread(workspace).await.unwrap().id;
        let delayed = TestServer::start().await;
        let release = Arc::new(Notify::new());
        let mut catalog = default_catalog();
        catalog.body.insert(0, Piece::Wait(Arc::clone(&release)));
        delayed.always("GET", "/v1/models", catalog);
        delayed.reply(done());
        let other = scene.env.other_runtime(&delayed, |options| options).await;
        let sending = tokio::spawn(async move {
            let prompt = Prompt::text("follow up").with_checkout(CheckoutMode::Isolated);
            if send_now {
                other
                    .send_now(thread, prompt)
                    .await
                    .unwrap()
                    .started()
                    .unwrap()
            } else {
                other
                    .prompt_thread(thread, prompt)
                    .await
                    .unwrap()
                    .started()
                    .unwrap()
            }
        });
        wait_for(|| !delayed.fixed_requests().is_empty()).await;

        scene.server.reply(done());
        let first = scene
            .env
            .runtime
            .prompt_thread(thread, Prompt::text("start locally"))
            .await
            .unwrap()
            .started()
            .unwrap();
        let (_, outcome) = finish(first).await;
        assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));

        release.notify_one();
        let follow_up = tokio::time::timeout(PATIENCE, sending)
            .await
            .unwrap()
            .unwrap();
        let (_, outcome) = finish(follow_up).await;
        assert_eq!(outcome.turn.index, 1);
        assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
        assert_eq!(
            scene.env.runtime.thread_isolation(thread).await.unwrap(),
            None
        );
        assert!(!scene.own(thread).exists());
    }
}

fn worktree_gate(ready: &Path, release: &Path) -> serde_json::Value {
    serde_json::json!({
        "WorktreeCreate": [{ "hooks": [{ "type": "command", "command": format!(
            "touch '{}'; while [ ! -f '{}' ]; do sleep 0.05; done",
            ready.display(), release.display()
        ) }] }]
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_first_turn_keeps_its_lease_while_the_checkout_is_prepared() {
    let gate = tempfile::tempdir().unwrap();
    let ready = gate.path().join("ready");
    let release = gate.path().join("release");
    let mut settings = isolated();
    settings["hooks"] = worktree_gate(&ready, &release);
    let scene = Scene::new(settings).await;
    repository(&scene.project());
    let (workspace, _) = project(&scene).await;
    let thread = scene.env.runtime.create_thread(workspace).await.unwrap().id;
    let other = scene
        .env
        .other_runtime(&scene.server, |options| {
            options.with_turn_lease(Duration::from_secs(30), Duration::from_millis(20))
        })
        .await;
    scene.server.reply(done());

    let sending = tokio::spawn(async move {
        other
            .prompt_thread(thread, Prompt::text("fix the parser"))
            .await
    });
    wait_for(|| ready.is_file()).await;
    let db = scene.env.other_connection();
    let turn = db.open_turn(thread).unwrap().unwrap();
    let before = db.turn_lease(turn.id).unwrap();
    scene.env.clock.advance(30_001);
    let (turn_id, clock) = (turn.id, Arc::clone(&scene.env.clock));
    wait_for(move || {
        db.turn_lease(turn_id)
            .unwrap()
            .is_some_and(|lease| lease.expires_at > clock.now())
    })
    .await;
    assert!(before.is_some());
    assert!(
        scene
            .env
            .runtime
            .close_expired_turn(thread)
            .await
            .unwrap()
            .is_none()
    );
    std::fs::write(&release, "continue").unwrap();

    let sent = tokio::time::timeout(PATIENCE, sending)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let (_, outcome) = finish(sent.started().unwrap()).await;
    assert_eq!(outcome.turn.id, turn.id);
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert!(scene.copy(thread).await.is_dir());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_folder_of_a_thread_without_a_project_is_not_a_project_to_create_a_thread_in() {
    let scene = Scene::new(isolated()).await;
    let loose = scene
        .env
        .runtime
        .create_thread_without_project()
        .await
        .unwrap();

    let refused = scene
        .env
        .runtime
        .create_thread(loose.workspace_id)
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            trama_runtime::RuntimeError::Db(trama_db::DbError::NotFound { entity: "workspace", id })
                if *id == loose.workspace_id.to_string()
        ),
        "{refused:?}"
    );
    let listed = scene.env.runtime.instance_threads().await.unwrap();
    assert_eq!(listed.threads.len(), 1);
    assert!(listed.projects.is_empty());
}
