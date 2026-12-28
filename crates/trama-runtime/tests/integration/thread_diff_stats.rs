//! The diff of the branch a thread's sidebar row shows (#219, B9 of #164), as the reference's
//! `BranchDiffStats`: the lines added and deleted against the default branch.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use serde_json::json;
use trama_core::ThreadId;
use trama_runtime::{
    BranchStats, DiffBase, DiffError, LineCounts, NoDefaultBranch, Prompt, Runtime,
};

use crate::isolation::{Scene, done, git, repository};

const fn counts(added: usize, deleted: usize) -> BranchStats {
    BranchStats::Counts(LineCounts { added, deleted })
}

/// A repository on `main`, its default branch, with a branch `feature` checked out.
fn on_a_branch(dir: &Path) {
    repository(dir);
    git(dir, &["branch", "-M", "main"]);
    git(dir, &["config", "init.defaultBranch", "main"]);
    git(dir, &["checkout", "-q", "-b", "feature"]);
}

async fn stats(runtime: &Runtime, thread: ThreadId) -> BranchStats {
    let mut stats = runtime.branch_stats(vec![thread]).await;
    assert_eq!(stats.len(), 1);
    assert_eq!(stats[0].0, thread);
    stats.remove(0).1
}

async fn thread_in(scene: &Scene) -> ThreadId {
    scene.server.reply(done());
    scene.run(Prompt::text("look")).await.0
}

#[tokio::test(flavor = "multi_thread")]
async fn the_stats_add_commits_uncommitted_lines_and_new_files_but_not_ignored_ones() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    on_a_branch(&project);
    let thread = thread_in(&scene).await;
    fs::write(project.join("a.txt"), "um\ndois\n").unwrap();
    git(&project, &["commit", "-q", "-am", "dois"]);
    fs::write(project.join("a.txt"), "dois\ntres\n").unwrap();
    fs::write(project.join("new.txt"), "n\n").unwrap();
    fs::write(project.join(".gitignore"), "skipped.txt\n").unwrap();
    fs::write(project.join("skipped.txt"), "no\n").unwrap();

    // a.txt: "um" out, "dois" and "tres" in; new.txt and .gitignore: one line each.
    assert_eq!(stats(&scene.env.runtime, thread).await, counts(4, 1));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_base_chosen_in_the_thread_does_not_change_the_stats() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    on_a_branch(&project);
    let thread = thread_in(&scene).await;
    fs::write(project.join("a.txt"), "um\ndois\n").unwrap();
    git(&project, &["commit", "-q", "-am", "dois"]);
    scene
        .env
        .runtime
        .set_thread_diff_base(thread, DiffBase::LastCommit)
        .await
        .unwrap();

    assert_eq!(stats(&scene.env.runtime, thread).await, counts(1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn threads_of_the_same_checkout_get_the_same_stats() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    on_a_branch(&project);
    let first = thread_in(&scene).await;
    let second = thread_in(&scene).await;
    fs::write(project.join("a.txt"), "um\ndois\n").unwrap();

    let found = scene.env.runtime.branch_stats(vec![first, second]).await;
    assert_eq!(found, [(first, counts(1, 0)), (second, counts(1, 0))]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_without_git_or_without_a_commit_counts_nothing() {
    let scene = Scene::new(json!({})).await;
    let thread = thread_in(&scene).await;
    fs::write(scene.project().join("loose.txt"), "solto\n").unwrap();
    assert_eq!(stats(&scene.env.runtime, thread).await, counts(0, 0));

    git(&scene.project(), &["init", "-q"]);
    assert_eq!(stats(&scene.env.runtime, thread).await, counts(0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_default_branch_the_stats_are_unavailable() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let thread = thread_in(&scene).await;

    assert_eq!(
        stats(&scene.env.runtime, thread).await,
        BranchStats::Unavailable(DiffError::NoDefaultBranch(NoDefaultBranch::Unset))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attached_project_adds_to_the_stats() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    on_a_branch(&project);
    let api = fs::canonicalize(scene.env.dir.path()).unwrap().join("api");
    on_a_branch(&api);
    let thread = thread_in(&scene).await;
    scene
        .env
        .runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();
    fs::write(project.join("a.txt"), "um\ndois\n").unwrap();
    fs::write(api.join("a.txt"), "api\n").unwrap();

    assert_eq!(stats(&scene.env.runtime, thread).await, counts(2, 1));
}
