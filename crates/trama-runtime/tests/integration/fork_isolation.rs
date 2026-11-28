//! The fork's own copy of the checkout (L43, #142): as in the reference ("This fork is isolated
//! from its parent thread", "It starts with an isolated copy of the parent thread"), a fork works in
//! an isolated checkout made from where its origin works, with the origin's uncommitted changes. The
//! fork's edits never reach the origin's folder, and archiving the origin leaves the fork's copy.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;

use serde_json::json;
use trama_runtime::{MachineSample, Prompt, RuntimeError};

use crate::common::machine::FakeMachine;
use crate::common::{finish, wait_until};
use crate::isolation::{Scene, done, editing, git, isolated, repository, tool_call};

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_a_local_thread_works_in_a_copy_with_the_uncommitted_changes() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    fs::write(project.join("a.txt"), "changed\n").unwrap();
    fs::write(project.join("new.txt"), "new\n").unwrap();
    fs::create_dir(project.join("docs")).unwrap();
    std::os::unix::fs::symlink("../new.txt", project.join("docs/link.txt")).unwrap();
    fs::write(project.join("gone.txt"), "gone\n").unwrap();
    git(&project, &["add", "gone.txt"]);
    git(&project, &["commit", "-q", "-m", "add gone.txt"]);
    fs::remove_file(project.join("gone.txt")).unwrap();

    let fork = scene.env.runtime.fork_thread(origin, None).await.unwrap();

    let copy = scene.copy(fork.id).await;
    assert!(copy.join(".git").is_file(), "the copy is a git worktree");
    assert!(
        !copy.join("gone.txt").exists(),
        "a deleted file stays deleted"
    );
    assert_eq!(
        fs::read_link(copy.join("docs/link.txt")).unwrap(),
        std::path::Path::new("../new.txt")
    );
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "changed\n");
    assert_eq!(fs::read_to_string(copy.join("new.txt")).unwrap(), "new\n");
    let head = |dir| git(dir, &["rev-parse", "HEAD"]);
    assert_eq!(head(&copy), head(&project));
    let threads = scene.env.other_connection();
    assert_ne!(
        threads.thread(fork.id).unwrap().checkout_id,
        threads.thread(origin).unwrap().checkout_id
    );
    assert_eq!(
        fork.checkout_id,
        threads.thread(fork.id).unwrap().checkout_id
    );
    fs::write(copy.join("a.txt"), "in the fork\n").unwrap();
    assert_eq!(
        fs::read_to_string(project.join("a.txt")).unwrap(),
        "changed\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_is_listed_only_after_its_checkout_is_ready() {
    let scene = Scene::new(json!({ "workspace": { "prepare_timeout_secs": 120 } })).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;

    let ready = scene.env.dir.path().join("prepare-ready");
    let release = scene.env.dir.path().join("prepare-release");
    let prepare = project.join(".trama/prepare");
    fs::write(
        &prepare,
        format!(
            "#!/bin/sh\ntouch '{}'\nwhile [ ! -f '{}' ]; do sleep 0.05; done\n",
            ready.display(),
            release.display()
        ),
    )
    .unwrap();
    fs::set_permissions(prepare, fs::Permissions::from_mode(0o755)).unwrap();
    let runtime = scene.env.runtime.clone();
    let task = tokio::spawn(async move { runtime.fork_thread(origin, None).await });
    wait_until("the fork's prepare starting", async || {
        assert!(!task.is_finished(), "the fork stopped before its prepare");
        ready.exists().then_some(())
    })
    .await;

    let listed = scene.env.runtime.workspace_threads().await.unwrap();
    fs::write(release, "").unwrap();
    let fork = task.await.unwrap().unwrap();

    assert_eq!(listed.iter().flat_map(|group| &group.threads).count(), 1);
    assert!(scene.copy(fork.id).await.is_dir());
    let listed = scene.env.runtime.workspace_threads().await.unwrap();
    assert!(
        listed
            .iter()
            .flat_map(|group| &group.threads)
            .any(|row| row.thread.id == fork.id)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_of_an_isolated_thread_copies_its_copy_and_outlives_its_archive() {
    let scene = Scene::new(isolated()).await;
    let project = scene.project();
    repository(&project);
    let commit = "git add a.txt && git commit -q -m 'change a.txt'";
    scene.server.reply(editing("a.txt", "um\n", "dois\n"));
    scene
        .server
        .reply(tool_call("terminal", &json!({ "command": commit })));
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("change and commit")).await;
    let parent = scene.copy(origin).await;
    fs::write(parent.join("loose.txt"), "loose\n").unwrap();

    let fork = scene.env.runtime.fork_thread(origin, None).await.unwrap();

    let copy = scene.copy(fork.id).await;
    assert_ne!(copy, parent);
    let head = |dir| git(dir, &["rev-parse", "HEAD"]);
    assert_eq!(
        head(&copy),
        head(&parent),
        "the fork starts at the parent's commit"
    );
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    assert_eq!(
        fs::read_to_string(copy.join("loose.txt")).unwrap(),
        "loose\n"
    );
    let isolation = scene
        .env
        .runtime
        .thread_isolation(fork.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        isolation.origin,
        scene.checkout().await,
        "the fork's work goes back where the parent's does"
    );

    scene.env.runtime.archive_thread(origin).await.unwrap();

    assert!(!parent.exists());
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    let status = git(&copy, &["status", "--porcelain"]);
    assert!(
        status.lines().any(|line| line == "?? loose.txt"),
        "{status}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_in_a_virtual_workspace_edits_its_copies_of_the_members() {
    let scene = Scene::new(json!({})).await;
    let base = fs::canonicalize(scene.env.dir.path()).unwrap();
    let trama = base.join("Projects/trama");
    repository(&trama);
    let api = base.join("work/api");
    fs::create_dir_all(&api).unwrap();
    fs::write(api.join("b.txt"), "b\n").unwrap();
    scene
        .env
        .runtime
        .create_virtual_workspace(
            "all",
            &[
                ("trama".to_owned(), trama.clone()),
                ("api".to_owned(), api.clone()),
            ],
        )
        .await
        .unwrap();
    let opened = scene.env.runtime.open_workspace(&trama).await.unwrap();
    scene.server.reply(done());
    let handle = scene
        .env
        .runtime
        .start_thread_with_primary(
            opened.virtual_root.unwrap(),
            Some(opened.opened.checkout.id),
            Prompt::text("look"),
        )
        .await
        .unwrap();
    let origin = handle.thread();
    finish(handle).await;
    fs::write(trama.join("a.txt"), "changed\n").unwrap();
    fs::write(api.join("b.txt"), "B\n").unwrap();
    scene
        .server
        .reply(editing("api/b.txt", "B\n", "in the fork\n"));
    scene.server.reply(done());

    let (fork, sent) = scene
        .env
        .runtime
        .send_to_fork(origin, Prompt::text("edit b"))
        .await
        .unwrap();
    finish(sent.started().unwrap()).await;

    let copy = scene.copy(fork.id).await;
    assert_eq!(copy, scene.own(fork.id));
    assert!(copy.join("trama/.git").is_file());
    assert_eq!(
        fs::read_to_string(copy.join("trama/a.txt")).unwrap(),
        "changed\n"
    );
    assert_eq!(
        fs::read_to_string(copy.join("api/b.txt")).unwrap(),
        "in the fork\n"
    );
    assert_eq!(
        fs::read_to_string(api.join("b.txt")).unwrap(),
        "B\n",
        "the fork never edits the original members"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_room_for_its_copy_the_fork_is_not_made() {
    let machine = FakeMachine::default();
    let scene = Scene::with(json!({}), machine.clone()).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    machine.set(MachineSample {
        disk_free_gib: Some(5.0),
        ..MachineSample::default()
    });

    let refused = scene.env.runtime.fork_thread(origin, None).await;

    let Err(RuntimeError::ForkNotIsolated { thread, reason }) = refused else {
        panic!("a fork without its copy is refused: {refused:?}");
    };
    assert_eq!(thread, origin);
    assert!(reason.contains("5.0 GiB"), "{reason}");
    let threads = scene.env.runtime.instance_threads().await.unwrap();
    assert_eq!(
        threads
            .projects
            .iter()
            .flat_map(|workspace| &workspace.threads)
            .count(),
        1,
        "only the origin is left"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unborn_git_checkout_refuses_a_fork_without_publishing_it() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    git(&project, &["init", "-q"]);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;

    let refused = scene
        .env
        .runtime
        .fork_thread(origin, None)
        .await
        .unwrap_err();
    assert!(matches!(refused, RuntimeError::ForkNotIsolated { thread, .. } if thread == origin));
    let listed = scene.env.runtime.workspace_threads().await.unwrap();
    assert_eq!(listed.iter().flat_map(|group| &group.threads).count(), 1);
    let worktrees = git(&project, &["worktree", "list", "--porcelain"]);
    assert_eq!(
        worktrees
            .lines()
            .filter(|line| line.starts_with("worktree "))
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_a_thread_takes_the_copies_of_its_forks_and_asks_before_losing_their_work() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    fs::write(project.join("a.txt"), "changed\n").unwrap();
    let fork = scene.env.runtime.fork_thread(origin, None).await.unwrap();
    let copy = scene.copy(fork.id).await;
    let other = scene.env.runtime.fork_thread(origin, None).await.unwrap();
    let other_copy = scene.copy(other.id).await;

    let refused = scene.env.runtime.delete_thread(origin).await;

    let Err(RuntimeError::UnmergedWork { thread, lost, .. }) = refused else {
        panic!("the fork's uncommitted work asks for discard: {refused:?}");
    };
    assert_eq!(thread, origin);
    for root in [&copy, &other_copy] {
        let path = root.to_string_lossy();
        assert!(lost.iter().any(|line| line.starts_with(path.as_ref())));
    }
    assert!(copy.exists());
    assert!(scene.env.other_connection().thread(origin).is_ok());

    scene
        .env
        .runtime
        .delete_thread_with(origin, true)
        .await
        .unwrap();

    assert!(!copy.exists());
    assert!(!other_copy.exists());
    let branches = git(&project, &["branch", "--list", "trama/*"]);
    assert!(branches.trim().is_empty(), "{branches}");
    assert_eq!(
        fs::read_to_string(project.join("a.txt")).unwrap(),
        "changed\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_that_refuses_to_remove_one_fork_keeps_all_copies() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (origin, _) = scene.run(Prompt::text("start")).await;
    let first = scene.env.runtime.fork_thread(origin, None).await.unwrap();
    let second = scene.env.runtime.fork_thread(origin, None).await.unwrap();
    let first_copy = scene.copy(first.id).await;
    let second_copy = scene.copy(second.id).await;
    let directory = second_copy.to_str().unwrap();
    fs::write(scene.env.runtime.instance().settings(), json!({
        "hooks": {
            "WorktreeRemove": [{ "hooks": [{ "type": "command", "command": format!("test \"$PWD\" != '{directory}'") }] }]
        }
    }).to_string()).unwrap();

    let result = scene.env.runtime.delete_thread_with(origin, true).await;

    assert!(matches!(result, Err(RuntimeError::IsolationRefused { .. })));
    assert!(first_copy.exists());
    assert!(second_copy.exists());
    let db = scene.env.other_connection();
    assert!(db.thread(first.id).is_ok());
    assert!(db.thread(second.id).is_ok());
}
