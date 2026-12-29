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

#[tokio::test(flavor = "multi_thread")]
async fn branch_diff_counts_match_changes_for_renames_links_large_and_binary_files() {
    let scene = Scene::new(json!({})).await;
    let root = scene.project();
    on_a_branch(&root);
    fs::write(root.join("old.txt"), "one\ntwo\nthree\nfour\n").unwrap();
    fs::write(root.join("image.bin"), b"\0before").unwrap();
    std::os::unix::fs::symlink("before", root.join("link")).unwrap();
    git(&root, &["add", "."]);
    git(&root, &["commit", "-qm", "Fixtures"]);
    git(&root, &["branch", "-f", "main", "HEAD"]);
    let thread = thread_in(&scene).await;

    git(&root, &["mv", "old.txt", "new.txt"]);
    fs::write(root.join("new.txt"), "one\ntwo\nthree\nfive\n").unwrap();
    fs::write(root.join("image.bin"), b"\0after").unwrap();
    fs::remove_file(root.join("link")).unwrap();
    std::os::unix::fs::symlink("after", root.join("link")).unwrap();
    fs::write(root.join("untracked.txt"), "untracked\n").unwrap();
    fs::File::create(root.join("oversized"))
        .unwrap()
        .set_len(5 * 1024 * 1024)
        .unwrap();

    let runtime = &scene.env.runtime;
    let diff = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    let files = diff.projects[0].changes.as_ref().unwrap();
    assert!(
        files
            .iter()
            .any(|file| file.status == trama_runtime::FileStatus::Renamed)
    );
    assert_eq!(
        diff.counts(),
        LineCounts {
            added: 3,
            deleted: 2
        }
    );
    assert_eq!(
        stats(runtime, thread).await,
        BranchStats::Counts(diff.counts())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_diff_reports_a_git_probe_failure_and_can_read_again() {
    let scene = Scene::new(json!({})).await;
    let root = scene.project();
    on_a_branch(&root);
    let thread = thread_in(&scene).await;
    let config = root.join(".git/config");
    let original = fs::read(&config).unwrap();
    fs::write(&config, "[broken\n").unwrap();

    let runtime = &scene.env.runtime;
    let BranchStats::Unavailable(DiffError::Unreadable(reason)) = stats(runtime, thread).await
    else {
        panic!("a broken repository must surface Git's failure");
    };
    assert!(reason.contains(".git/config"), "{reason}");
    let changes = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    assert_eq!(
        changes.projects[0].changes,
        Err(DiffError::Unreadable(reason))
    );

    fs::write(config, original).unwrap();
    fs::write(root.join("a.txt"), "um\ndois\n").unwrap();
    assert_eq!(stats(runtime, thread).await, counts(1, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_diff_reports_a_head_that_points_at_a_missing_object() {
    let scene = Scene::new(json!({})).await;
    let root = scene.project();
    on_a_branch(&root);
    let thread = thread_in(&scene).await;
    fs::write(
        root.join(".git/refs/heads/feature"),
        "1111111111111111111111111111111111111111\n",
    )
    .unwrap();

    let runtime = &scene.env.runtime;
    let BranchStats::Unavailable(DiffError::Unreadable(reason)) = stats(runtime, thread).await
    else {
        panic!("a HEAD with a missing object is not an unborn branch");
    };
    assert!(!reason.is_empty());
    let diff = runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    assert_eq!(diff.projects[0].changes, Err(DiffError::Unreadable(reason)));
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_diff_pass_yields_between_checkouts_and_reuses_them_after_resuming() {
    let scene = Scene::new(json!({})).await;
    let root = scene.project();
    on_a_branch(&root);
    let attached = fs::canonicalize(scene.env.dir.path())
        .unwrap()
        .join("attached");
    on_a_branch(&attached);
    let idle = thread_in(&scene).await;
    let selected = thread_in(&scene).await;
    let runtime = &scene.env.runtime;
    runtime.attach_project(idle, &attached, None).await.unwrap();
    fs::write(root.join("a.txt"), "um\ndois\n").unwrap();
    fs::write(attached.join("a.txt"), "changed\n").unwrap();

    let mut pass = runtime.branch_stats_pass();
    let mut idle_read = pass.prepare(idle).await.unwrap();
    assert_eq!(
        pass.advance(&mut idle_read).await,
        None,
        "only one checkout has been read"
    );
    fs::write(root.join("a.txt"), "um\n").unwrap();

    let mut selected_read = pass.prepare(selected).await.unwrap();
    assert_eq!(
        pass.advance(&mut selected_read).await,
        Some(counts(1, 0)),
        "the shared checkout was not read again"
    );
    assert_eq!(pass.advance(&mut idle_read).await, Some(counts(2, 1)));
}
