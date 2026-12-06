//! Whether a thread has changes (L152), which chooses the drawer's panel in the app: uncommitted
//! changes in its checkout, new files included but not the checkout's marker, or a difference from
//! the default branch of `origin`. A checkout outside git has none.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use serde_json::json;
use trama_runtime::Prompt;

use crate::isolation::{Scene, done, git, repository};

#[tokio::test(flavor = "multi_thread")]
async fn a_clean_checkout_has_no_changes_and_an_edit_or_a_new_file_has() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    assert!(
        !runtime.thread_has_changes(thread).await.unwrap(),
        "the checkout's marker is not a change"
    );

    fs::write(project.join("b.txt"), "dois\n").unwrap();
    assert!(runtime.thread_has_changes(thread).await.unwrap());
    fs::remove_file(project.join("b.txt")).unwrap();
    fs::write(project.join("a.txt"), "outro\n").unwrap();
    assert!(runtime.thread_has_changes(thread).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_commit_beyond_the_default_branch_is_a_change() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let remote = fs::canonicalize(scene.env.dir.path())
        .unwrap()
        .join("remote.git");
    fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(&project, &["branch", "-M", "main"]);
    git(
        &project,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&project, &["push", "-q", "origin", "main"]);
    git(&project, &["remote", "set-head", "origin", "main"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    assert!(!runtime.thread_has_changes(thread).await.unwrap());

    git(&project, &["checkout", "-q", "-b", "feature"]);
    fs::write(project.join("a.txt"), "outro\n").unwrap();
    git(&project, &["commit", "-q", "-am", "muda"]);
    assert!(runtime.thread_has_changes(thread).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_outside_git_has_no_changes() {
    let scene = Scene::new(json!({})).await;
    fs::write(scene.project().join("notes.md"), "texto\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    assert!(!scene.env.runtime.thread_has_changes(thread).await.unwrap());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unavailable_default_branch_does_not_count_as_a_change() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    git(
        &project,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/missing",
        ],
    );
    assert!(!scene.env.runtime.thread_has_changes(thread).await.unwrap());
}
