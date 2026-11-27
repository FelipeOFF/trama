//! "New Thread in" a project (#156): the thread is born empty in the project, with no copy and no
//! branch, and its isolated checkout is born with its first turn, as a new thread's.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::isolation::{Scene, done, git, isolated, repository};

use trama_core::{CheckoutId, WorkspaceId};
use trama_runtime::{InstanceEvent, Prompt, TurnEvent};

use crate::common::finish;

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
        events.recv().await.unwrap(),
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
        .unwrap();
    finish(handle).await;

    let copy = scene.copy(thread.id).await;
    let branch = git(&copy, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(branch.trim(), "trama/fix-the-parser");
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
