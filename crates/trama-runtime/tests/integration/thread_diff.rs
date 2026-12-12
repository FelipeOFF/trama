//! The diff of a thread's changes (#206, L149): the files changed in each of its checkouts against
//! the chosen base, with the lines added and deleted, as the reference's `ThreadDiff`.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use serde_json::json;
use trama_db::LastTurnMissing;
use trama_runtime::{
    DiffBase, DiffError, FileStatus, LineCounts, LineOp, NoDefaultBranch, Prompt, SeenFile,
    SeenMark, Side,
};

use crate::isolation::{Scene, done, editing, git, repository};

const fn counts(added: usize, deleted: usize) -> LineCounts {
    LineCounts { added, deleted }
}

#[tokio::test(flavor = "multi_thread")]
async fn last_commit_lists_the_uncommitted_files_with_their_line_counts() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    fs::write(project.join("gone.txt"), "x\ny\n").unwrap();
    git(&project, &["add", "gone.txt"]);
    git(&project, &["commit", "-q", "-m", "gone"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    fs::write(project.join("a.txt"), "um\ndois\ntres\n").unwrap();
    fs::create_dir(project.join("src")).unwrap();
    fs::write(project.join("src/new.rs"), "fn main() {}\n").unwrap();
    fs::remove_file(project.join("gone.txt")).unwrap();

    let diff = scene
        .env
        .runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    assert_eq!(diff.projects.len(), 1);
    let files = diff.projects[0].changes.as_ref().unwrap();
    let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    assert_eq!(
        paths,
        [
            Path::new("a.txt"),
            Path::new("gone.txt"),
            Path::new("src/new.rs")
        ],
        "sorted by path, without the checkout's marker"
    );

    assert_eq!(files[0].status, FileStatus::Modified);
    assert_eq!(files[0].counts, counts(2, 0));
    assert_eq!(files[0].old, Side::Text("um\n".into()));
    assert_eq!(files[0].new, Side::Text("um\ndois\ntres\n".into()));
    assert_eq!(
        files[0].ops,
        [
            LineOp::Equal {
                old: 0,
                new: 0,
                len: 1
            },
            LineOp::Insert { new: 1, len: 2 },
        ]
    );

    assert_eq!(files[1].status, FileStatus::Deleted);
    assert_eq!(files[1].counts, counts(0, 2));
    assert_eq!(files[1].new, Side::Absent);

    assert_eq!(files[2].status, FileStatus::Added);
    assert_eq!(files[2].counts, counts(1, 0));
    assert_eq!(files[2].old, Side::Absent);
    assert_eq!(diff.counts(), counts(3, 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_binary_file_has_no_line_counts() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    fs::write(project.join("image.png"), [0x89, b'P', b'N', b'G', 0, 1, 2]).unwrap();

    let diff = scene
        .env
        .runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let files = diff.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].new, Side::Binary);
    assert_eq!(files[0].counts, counts(0, 0));
    assert!(files[0].ops.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn binary_and_large_file_edits_change_their_review_revisions() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let binary = project.join("image.bin");
    let large = project.join("large.txt");
    let contents = |byte| [vec![b'a'; 4 * 1024 * 1024], vec![byte]].concat();
    fs::write(&binary, [0, 1]).unwrap();
    fs::write(&large, contents(b'b')).unwrap();
    git(&project, &["add", "image.bin", "large.txt"]);
    git(&project, &["commit", "-q", "-m", "Add review fixtures"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    for base in [DiffBase::LastCommit, DiffBase::LastTurn] {
        fs::write(&binary, [0, 2]).unwrap();
        fs::write(&large, contents(b'c')).unwrap();
        let before = runtime.thread_diff(thread, &base).await.unwrap();
        fs::write(&binary, [0, 3]).unwrap();
        fs::write(&large, contents(b'd')).unwrap();
        let after = runtime.thread_diff(thread, &base).await.unwrap();
        let files = |diff: trama_runtime::ThreadDiff| {
            diff.projects.into_iter().next().unwrap().changes.unwrap()
        };
        let (before, after) = (files(before), files(after));
        assert_eq!(before.len(), 2);
        assert_eq!(after.len(), 2);
        for (old, new) in before.iter().zip(after.iter()) {
            assert_eq!(old.path, new.path);
            assert_eq!(new.new, Side::Binary);
            assert_ne!(old.revision(), new.revision(), "{:?} in {base:?}", new.path);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_staged_rename_keeps_both_paths_and_large_deleted_files_stay_opaque() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let old = "old\nname.txt";
    let new = "new\nname.txt";
    fs::write(project.join(old), "move me\n").unwrap();
    fs::File::create(project.join("large.dat"))
        .unwrap()
        .set_len(32 * 1024 * 1024)
        .unwrap();
    git(&project, &["add", old, "large.dat"]);
    git(&project, &["commit", "-q", "-m", "Add fixtures"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    git(&project, &["mv", old, new]);
    fs::remove_file(project.join("large.dat")).unwrap();
    let diff = scene
        .env
        .runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let files = diff.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files[0].path, Path::new("large.dat"));
    assert_eq!(files[0].status, FileStatus::Deleted);
    assert_eq!(files[0].old, Side::Binary);
    assert_eq!(files[0].new, Side::Absent);
    assert_eq!(files[1].path, Path::new(new));
    assert_eq!(files[1].status, FileStatus::Renamed);
    assert_eq!(files[1].old_path.as_deref(), Some(Path::new(old)));
    assert_eq!(files[1].old, Side::Text("move me\n".into()));
    assert_eq!(files[1].new, files[1].old);
    assert_eq!(files[1].counts, counts(0, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn replacing_a_tracked_directory_with_a_symlink_leaves_its_files_deleted() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    fs::create_dir(project.join("sub")).unwrap();
    fs::write(project.join("sub/a.txt"), "inside\n").unwrap();
    git(&project, &["add", "sub/a.txt"]);
    git(&project, &["commit", "-q", "-m", "Add subfolder"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("a.txt"), "outside\n").unwrap();
    fs::remove_dir_all(project.join("sub")).unwrap();
    std::os::unix::fs::symlink(external.path(), project.join("sub")).unwrap();
    let diff = scene
        .env
        .runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let files = diff.projects[0].changes.as_ref().unwrap();
    assert_eq!(files[0].path, Path::new("sub"));
    assert_eq!(files[0].new.text(), external.path().to_str());
    assert_eq!(files[1].path, Path::new("sub/a.txt"));
    assert_eq!(files[1].new, Side::Absent);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_checkout_outside_git_cannot_be_compared() {
    let scene = Scene::new(json!({})).await;
    fs::write(scene.project().join("notes.md"), "texto\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;

    let diff = scene
        .env
        .runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    assert_eq!(diff.projects[0].changes, Err(DiffError::Unavailable));
    assert!(
        !scene
            .env
            .runtime
            .thread_has_changes(thread, &DiffBase::LastCommit)
            .await
            .unwrap()
    );
}

/// A repository on `main` pushed to a bare `origin`, with `origin/HEAD` set.
fn with_origin(scene: &Scene, project: &Path) {
    let remote = fs::canonicalize(scene.env.dir.path())
        .unwrap()
        .join("remote.git");
    fs::create_dir(&remote).unwrap();
    git(&remote, &["init", "-q", "--bare"]);
    git(project, &["branch", "-M", "main"]);
    git(
        project,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(project, &["push", "-q", "origin", "main"]);
    git(project, &["remote", "set-head", "origin", "main"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn branch_compares_with_the_merge_base_of_the_default_branch() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    with_origin(&scene, &project);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    let branch = DiffBase::default_branch();
    assert!(!runtime.thread_has_changes(thread, &branch).await.unwrap());

    git(&project, &["checkout", "-q", "-b", "feature"]);
    fs::write(project.join("a.txt"), "outro\n").unwrap();
    git(&project, &["commit", "-q", "-am", "muda"]);
    fs::write(project.join("b.txt"), "novo\n").unwrap();

    let diff = runtime.thread_diff(thread, &branch).await.unwrap();
    assert_eq!(diff.projects[0].branch.as_deref(), Some("origin/main"));
    let files = diff.projects[0].changes.as_ref().unwrap();
    let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    assert_eq!(paths, [Path::new("a.txt"), Path::new("b.txt")]);
    assert_eq!(files[0].counts, counts(1, 1));
    assert_eq!(files[0].old, Side::Text("um\n".into()));

    let uncommitted = runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let files = uncommitted.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 1, "the commit is not an uncommitted change");
    assert_eq!(files[0].path, Path::new("b.txt"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_picked_branch_replaces_the_default_one() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    git(&project, &["branch", "-M", "main"]);
    git(&project, &["checkout", "-q", "-b", "base"]);
    fs::write(project.join("a.txt"), "dois\n").unwrap();
    git(&project, &["commit", "-q", "-am", "base"]);
    git(&project, &["checkout", "-q", "-b", "feature"]);
    git(&project, &["config", "init.defaultBranch", "main"]);
    fs::write(project.join("c.txt"), "tres\n").unwrap();
    git(&project, &["add", "c.txt"]);
    git(&project, &["commit", "-q", "-m", "feature"]);
    // A tag points to a different commit and shares the local branch's name.
    git(&project, &["tag", "base"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;

    let default = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    assert_eq!(
        default.projects[0].changes.as_ref().unwrap().len(),
        2,
        "against the local main of init.defaultBranch, without a remote"
    );
    let checkout = default.projects[0].checkout;
    let picked = runtime
        .thread_diff(
            thread,
            &DiffBase::default_branch().with_branch(checkout, "base".to_owned()),
        )
        .await
        .unwrap();
    let files = picked.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, Path::new("c.txt"));
    assert_eq!(files[0].status, FileStatus::Added);

    assert_eq!(
        runtime.local_branches(thread, checkout).await.unwrap(),
        ["base", "feature", "main"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_base_errors_are_the_references() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    git(&project, &["branch", "-M", "trunk"]);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;

    let diff = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    assert_eq!(
        diff.projects[0].changes,
        Err(DiffError::NoDefaultBranch(NoDefaultBranch::Unset))
    );
    let checkout = diff.projects[0].checkout;
    git(&project, &["config", "init.defaultBranch", "main"]);
    let diff = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    assert_eq!(
        diff.projects[0].changes,
        Err(DiffError::NoDefaultBranch(NoDefaultBranch::NotInCheckout(
            "main".to_owned()
        )))
    );
    git(&project, &["remote", "add", "origin", "/nowhere"]);
    let diff = runtime
        .thread_diff(thread, &DiffBase::default_branch())
        .await
        .unwrap();
    assert_eq!(
        diff.projects[0].changes,
        Err(DiffError::NoDefaultBranch(
            NoDefaultBranch::RemoteWithoutHead("origin".to_owned())
        ))
    );

    git(&project, &["checkout", "-q", "--orphan", "other"]);
    git(&project, &["commit", "-q", "-m", "solta"]);
    let diff = runtime
        .thread_diff(
            thread,
            &DiffBase::default_branch().with_branch(checkout, "trunk".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(diff.projects[0].changes, Err(DiffError::NoCommonAncestor));

    let diff = runtime
        .thread_diff(
            thread,
            &DiffBase::default_branch().with_branch(checkout, "missing".to_owned()),
        )
        .await
        .unwrap();
    assert!(matches!(
        diff.projects[0].changes,
        Err(DiffError::Unresolved(_))
    ));
    assert!(
        !runtime
            .thread_has_changes(thread, &DiffBase::default_branch())
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_attached_project_has_its_own_diff_under_its_alias() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    let api = fs::canonicalize(scene.env.dir.path()).unwrap().join("api");
    repository(&api);
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    runtime.attach_project(thread, &api, None).await.unwrap();
    fs::write(api.join("a.txt"), "api\n").unwrap();

    let diff = runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let names: Vec<&str> = diff
        .projects
        .iter()
        .map(|project| project.name.as_str())
        .collect();
    assert_eq!(names.len(), 2);
    assert_eq!(names[1], "api");
    assert_eq!(diff.projects[0].changes, Ok(Vec::new()));
    assert_eq!(diff.projects[1].root, api);
    assert_eq!(diff.projects[1].changes.as_ref().unwrap().len(), 1);
    let api_checkout = diff.projects[1].checkout;
    git(&project, &["branch", "-M", "main"]);
    git(&project, &["config", "init.defaultBranch", "main"]);
    git(&api, &["branch", "only-in-api"]);
    let base = DiffBase::default_branch().with_branch(api_checkout, "only-in-api".to_owned());
    let compared = runtime.thread_diff(thread, &base).await.unwrap();
    assert_eq!(compared.projects[0].changes, Ok(Vec::new()));
    assert_eq!(compared.projects[1].branch.as_deref(), Some("only-in-api"));
    assert_eq!(compared.projects[1].changes.as_ref().unwrap().len(), 1);
    assert!(
        runtime
            .thread_has_changes(thread, &DiffBase::LastCommit)
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn last_turn_shows_only_what_the_last_turn_changed_since_its_start() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    repository(&project);
    fs::write(project.join("notes.txt"), "the person's, before the turn\n").unwrap();
    fs::write(project.join("old.txt"), "moved\n").unwrap();
    scene.server.reply(editing("a.txt", "um", "dois"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("edit")).await;
    fs::write(project.join("later.txt"), "after the turn\n").unwrap();
    fs::rename(project.join("old.txt"), project.join("new.txt")).unwrap();

    let runtime = &scene.env.runtime;
    let diff = runtime
        .thread_diff(thread, &DiffBase::LastTurn)
        .await
        .unwrap();
    assert_eq!(diff.projects.len(), 1);
    assert_eq!(diff.projects[0].branch, None);
    let files = diff.projects[0].changes.as_ref().unwrap();
    let paths: Vec<&Path> = files.iter().map(|file| file.path.as_path()).collect();
    assert_eq!(
        paths,
        [
            Path::new("a.txt"),
            Path::new("later.txt"),
            Path::new("new.txt")
        ],
        "the person's edit from before the turn is not the turn's change"
    );
    assert_eq!(files[0].status, FileStatus::Modified);
    assert_eq!(files[0].old, Side::Text("um\n".into()));
    assert_eq!(files[0].new, Side::Text("dois\n".into()));
    assert_eq!(files[0].counts, counts(1, 1));
    assert_eq!(files[1].status, FileStatus::Added);
    assert_eq!(files[1].old, Side::Absent);
    assert_eq!(files[2].status, FileStatus::Renamed);
    assert_eq!(files[2].old_path.as_deref(), Some(Path::new("old.txt")));
    assert_eq!(files[2].counts, counts(0, 0));
    assert!(
        runtime
            .thread_has_changes(thread, &DiffBase::LastTurn)
            .await
            .unwrap()
    );

    let since_commit = runtime
        .thread_diff(thread, &DiffBase::LastCommit)
        .await
        .unwrap();
    let since_commit = since_commit.projects[0].changes.as_ref().unwrap();
    assert!(
        since_commit
            .iter()
            .any(|file| file.path == Path::new("notes.txt")),
        "Last Commit still shows the person's edit"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn last_turn_works_outside_git_and_without_a_recorded_turn_it_has_no_base() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    fs::write(project.join("notes.md"), "texto\n").unwrap();
    scene.server.reply(editing("notes.md", "texto", "novo"));
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("edit")).await;
    let runtime = &scene.env.runtime;
    let api = fs::canonicalize(scene.env.dir.path()).unwrap().join("api");
    repository(&api);
    runtime.attach_project(thread, &api, None).await.unwrap();

    let diff = runtime
        .thread_diff(thread, &DiffBase::LastTurn)
        .await
        .unwrap();
    let files = diff.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, Path::new("notes.md"));
    assert_eq!(files[0].new, Side::Text("novo\n".into()));
    assert_eq!(
        diff.projects[1].changes,
        Err(DiffError::NoLastTurn(LastTurnMissing::NotRecorded)),
        "the last turn did not record the attached project"
    );

    let opened = runtime.open_workspace(project).await.unwrap();
    let fresh = runtime
        .create_thread(opened.opened.workspace.id)
        .await
        .unwrap();
    let diff = runtime
        .thread_diff(fresh.id, &DiffBase::LastTurn)
        .await
        .unwrap();
    assert_eq!(
        diff.projects[0].changes,
        Err(DiffError::NoLastTurn(LastTurnMissing::NoTurn))
    );
}

#[tokio::test]
async fn last_turn_lists_edits_to_text_stored_as_a_blob() {
    let scene = Scene::new(json!({})).await;
    let project = scene.project();
    let path = project.join("large.txt");
    let mut text = "a".repeat(1024 * 1024 + 1);
    fs::write(&path, &text).unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    let before = runtime
        .thread_diff(thread, &DiffBase::LastTurn)
        .await
        .unwrap();
    assert!(!before.has_changes());

    text.push('b');
    fs::write(path, &text).unwrap();
    let after = runtime
        .thread_diff(thread, &DiffBase::LastTurn)
        .await
        .unwrap();
    let files = after.projects[0].changes.as_ref().unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, Path::new("large.txt"));
    assert_eq!(files[0].status, FileStatus::Modified);
    assert_eq!(files[0].old, Side::Binary);
    assert_eq!(files[0].new.text(), Some(text.as_str()));
    assert!(files[0].ops.is_empty());
}

#[tokio::test]
async fn diff_choices_and_marks_persist_in_the_order_they_were_made() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    let runtime = &scene.env.runtime;
    let first = runtime.set_thread_diff_base(thread, DiffBase::LastTurn);
    let second = runtime.set_thread_diff_base(thread, DiffBase::LastCommit);
    second.await.unwrap();
    first.await.unwrap();
    let checkout = scene.checkout().await;
    let mark = |revision| {
        vec![SeenMark {
            checkout,
            base: "last_commit".to_owned(),
            path: "a.txt".into(),
            revision,
        }]
    };
    let marked = runtime.set_seen_files(thread, mark(Some("revision".to_owned())));
    let unmarked = runtime.set_seen_files(thread, mark(None));
    unmarked.await.unwrap();
    marked.await.unwrap();
    assert_eq!(
        runtime.thread_diff_base(thread).await.unwrap(),
        Some(DiffBase::LastCommit)
    );
    assert!(runtime.seen_files(thread).await.unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chosen_base_and_the_marks_of_each_base_come_back_in_another_runtime() {
    let scene = Scene::new(json!({})).await;
    repository(&scene.project());
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("look")).await;
    scene.server.reply(done());
    let (other, _) = scene.run(Prompt::text("look")).await;
    let checkout = scene.checkout().await;
    let runtime = &scene.env.runtime;
    assert_eq!(
        runtime.thread_diff_base(thread).await.unwrap(),
        Some(DiffBase::default_branch())
    );
    let develop = DiffBase::default_branch().with_branch(checkout, "develop".to_owned());
    runtime
        .set_thread_diff_base(thread, develop.clone())
        .await
        .unwrap();
    runtime
        .set_thread_diff_base(other, DiffBase::LastTurn)
        .await
        .unwrap();
    let mark = |base: &str, revision: &str| SeenMark {
        checkout,
        base: base.to_owned(),
        path: "a.txt".into(),
        revision: Some(revision.to_owned()),
    };
    runtime
        .set_seen_files(
            thread,
            vec![mark("last_turn", "r1"), mark("branch:develop", "r2")],
        )
        .await
        .unwrap();

    let reopened = scene
        .env
        .other_runtime(&scene.server, |options| options)
        .await;

    assert_eq!(
        reopened.thread_diff_base(thread).await.unwrap(),
        Some(develop)
    );
    assert_eq!(
        reopened.thread_diff_base(other).await.unwrap(),
        Some(DiffBase::LastTurn)
    );
    let seen = |base: &str, revision: &str| SeenFile {
        checkout,
        base: base.to_owned(),
        path: "a.txt".into(),
        revision: revision.to_owned(),
    };
    assert_eq!(
        reopened.seen_files(thread).await.unwrap(),
        [seen("branch:develop", "r2"), seen("last_turn", "r1")]
    );
}
