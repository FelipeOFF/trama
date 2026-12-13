//! "Clone Git Project" (#216) on the runtime's API: the clone goes to the managed folder under the
//! repository's name, a folder that holds a clone of the same remote is fetched, one that holds
//! something else makes the next clone take another name, `workspace.clone_dir` moves the folder,
//! and a clone that fails says why and leaves nothing behind.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common::{Env, TestServer};
use crate::isolation::{git, repository};

use std::fs;
use std::path::PathBuf;

use serde_json::json;
use trama_runtime::{CloneTarget, RuntimeError};

/// A repository with one commit, as the remote of a clone, and its address.
fn remote(env: &Env, name: &str) -> (PathBuf, String) {
    let dir = fs::canonicalize(env.dir.path())
        .unwrap()
        .join("remotes")
        .join(name);
    repository(&dir);
    let url = format!("file://{}", dir.display());
    (dir, url)
}

async fn env() -> Env {
    let server = TestServer::start().await;
    Env::new(&server).await
}

fn reason(error: &RuntimeError) -> &str {
    match error {
        RuntimeError::ProjectNotCloned { reason } => reason,
        other => panic!("not a clone error: {other:?}"),
    }
}

#[tokio::test]
async fn a_clone_goes_to_the_managed_folder_under_the_repository_name() {
    let env = env().await;
    let (_, url) = remote(&env, "api.git");

    let target = env.runtime.find_clone_target(&url).await.unwrap();
    assert_eq!(
        target.destination,
        env.runtime.instance().dir().join("projects").join("api")
    );
    assert!(!target.existing);
    assert!(!target.destination.exists(), "finding creates nothing");

    let root = env.runtime.clone_project(&target).await.unwrap();
    assert_eq!(root, target.destination);
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "um\n");
}

#[tokio::test]
async fn a_folder_with_a_clone_of_the_same_remote_is_fetched_not_cloned_again() {
    let env = env().await;
    let (remote_dir, url) = remote(&env, "api");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    let root = env.runtime.clone_project(&first).await.unwrap();

    fs::write(remote_dir.join("b.txt"), "dois\n").unwrap();
    git(&remote_dir, &["add", "b.txt"]);
    git(&remote_dir, &["commit", "-q", "-m", "segundo"]);

    // The same remote with a final slash is the same remote.
    let again = env
        .runtime
        .find_clone_target(&format!("{url}/"))
        .await
        .unwrap();
    assert!(again.existing, "{again:?}");
    assert_eq!(again.destination, root);
    env.runtime.clone_project(&again).await.unwrap();
    let fetched = git(&root, &["log", "--all", "--format=%s", "origin/main"]);
    assert!(fetched.contains("segundo"), "{fetched}");
}

#[tokio::test]
async fn a_folder_with_another_project_makes_the_clone_take_the_next_name() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let (_, other) = remote(&env, "elsewhere/api");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    env.runtime.clone_project(&first).await.unwrap();

    let second = env.runtime.find_clone_target(&other).await.unwrap();
    assert!(!second.existing);
    assert_eq!(
        second.destination,
        env.runtime.instance().dir().join("projects").join("api-2")
    );
    env.runtime.clone_project(&second).await.unwrap();
    let third = env.runtime.find_clone_target(&other).await.unwrap();
    assert!(third.existing);
    assert_eq!(third.destination, second.destination);
}

#[tokio::test]
async fn the_clone_dir_setting_moves_the_folder() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let elsewhere = fs::canonicalize(env.dir.path()).unwrap().join("code");
    fs::write(
        env.runtime.instance().settings(),
        serde_json::to_vec(&json!({ "workspace": { "clone_dir": elsewhere } })).unwrap(),
    )
    .unwrap();
    assert_eq!(env.runtime.clone_dir().unwrap(), elsewhere);

    let target = env.runtime.find_clone_target(&url).await.unwrap();
    assert_eq!(target.destination, elsewhere.join("api"));
    env.runtime.clone_project(&target).await.unwrap();
    assert!(elsewhere.join("api").join("a.txt").is_file());

    fs::write(
        env.runtime.instance().settings(),
        serde_json::to_vec(&json!({ "workspace": { "clone_dir": "~/repos" } })).unwrap(),
    )
    .unwrap();
    assert_eq!(env.runtime.clone_dir().unwrap(), env.home().join("repos"));
}

#[tokio::test]
async fn a_clone_that_fails_says_why_and_leaves_no_folder() {
    let env = env().await;
    let missing = fs::canonicalize(env.dir.path()).unwrap().join("nothing");
    let target = env
        .runtime
        .find_clone_target(&format!("file://{}", missing.display()))
        .await
        .unwrap();

    let error = env.runtime.clone_project(&target).await.unwrap_err();
    assert!(!reason(&error).is_empty());
    assert!(!target.destination.exists());
}

#[tokio::test]
async fn an_address_git_would_read_as_an_option_or_that_names_nothing_is_refused() {
    let env = env().await;
    for url in [
        "",
        "   ",
        "-",
        "--upload-pack=value",
        "ext::unsupported",
        "https://example.com/a b.git",
        "https://example.com/..",
        "/",
    ] {
        let error = env.runtime.find_clone_target(url).await.unwrap_err();
        assert!(!reason(&error).is_empty(), "{url:?}");
    }
}

#[tokio::test]
async fn a_fetch_refuses_an_origin_changed_after_finding_the_clone() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let (_, other) = remote(&env, "other");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    let root = env.runtime.clone_project(&first).await.unwrap();
    let fetch = env.runtime.find_clone_target(&url).await.unwrap();
    assert!(fetch.existing);
    git(&root, &["remote", "set-url", "origin", &other]);

    assert!(env.runtime.clone_project(&fetch).await.is_err());
    assert!(root.join("a.txt").is_file());
}

#[tokio::test]
async fn a_clone_never_takes_over_a_destination_created_in_the_meantime() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    fs::create_dir_all(&first.destination).unwrap();

    assert!(env.runtime.clone_project(&first).await.is_err());
    assert_eq!(fs::read_dir(&first.destination).unwrap().count(), 0);
}

#[cfg(unix)]
#[tokio::test]
async fn a_symlink_to_a_clone_outside_the_managed_directory_is_not_a_fetch_target() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let (_, other) = remote(&env, "outside");
    let outside = env.runtime.find_clone_target(&other).await.unwrap();
    let outside = env.runtime.clone_project(&outside).await.unwrap();
    git(&outside, &["remote", "set-url", "origin", &url]);
    let outside_path = env.dir.path().join("outside");
    fs::rename(&outside, &outside_path).unwrap();
    let link = outside.with_file_name("api");
    std::os::unix::fs::symlink(&outside_path, &link).unwrap();

    let target = env.runtime.find_clone_target(&url).await.unwrap();
    assert!(!target.existing);
    assert_eq!(target.destination, link.with_file_name("api-2"));
}

#[tokio::test]
async fn discovery_distinguishes_repositories_with_and_without_dot_git() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let (_, dot_git_url) = remote(&env, "api.git");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    env.runtime.clone_project(&first).await.unwrap();

    let second = env.runtime.find_clone_target(&dot_git_url).await.unwrap();
    assert!(!second.existing);
    assert_eq!(
        second.destination,
        first.destination.with_file_name("api-2")
    );
}

#[tokio::test]
async fn discovery_finds_a_clone_after_a_gap_in_the_suffixes() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let clone_dir = env.runtime.clone_dir().unwrap();
    let first = clone_dir.join("api");
    fs::create_dir_all(&first).unwrap();
    let suffixed = env.runtime.find_clone_target(&url).await.unwrap();
    assert_eq!(suffixed.destination, clone_dir.join("api-2"));
    env.runtime.clone_project(&suffixed).await.unwrap();
    fs::remove_dir(first).unwrap();

    let found = env.runtime.find_clone_target(&url).await.unwrap();
    assert!(found.existing);
    assert_eq!(found.destination, suffixed.destination);
}

#[tokio::test]
async fn discovery_does_not_inherit_the_managed_directorys_origin() {
    let env = env().await;
    let (_, url) = remote(&env, "api");
    let clone_dir = env.runtime.clone_dir().unwrap();
    repository(&clone_dir);
    git(&clone_dir, &["remote", "add", "origin", &url]);
    fs::create_dir(clone_dir.join("api")).unwrap();

    let found = env.runtime.find_clone_target(&url).await.unwrap();
    assert!(!found.existing);
    assert_eq!(found.destination, clone_dir.join("api-2"));
}

#[tokio::test]
async fn a_fetch_of_a_folder_that_lost_its_remote_fails_and_keeps_the_folder() {
    let env = env().await;
    let (remote_dir, url) = remote(&env, "api");
    let first = env.runtime.find_clone_target(&url).await.unwrap();
    let root = env.runtime.clone_project(&first).await.unwrap();
    fs::remove_dir_all(&remote_dir).unwrap();

    let target = CloneTarget {
        url,
        destination: root.clone(),
        existing: true,
    };
    let error = env.runtime.clone_project(&target).await.unwrap_err();
    assert!(!reason(&error).is_empty());
    assert!(
        root.join("a.txt").is_file(),
        "a failed fetch keeps the clone"
    );
}
