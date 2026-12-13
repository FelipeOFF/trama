#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;

use super::{Partial, checked_url, repository_name, same_remote};

#[test]
fn the_folder_is_the_repository_name_without_dot_git() {
    for (url, name) in [
        ("https://github.com/acme/api.git", "api"),
        ("https://github.com/acme/api/", "api"),
        ("git@github.com:acme/web-app.git", "web-app"),
        ("ssh://git@host:2222/srv/repos/tools", "tools"),
        ("file:///tmp/remotes/lib.git", "lib"),
        ("  https://example.com/a.b_c  ", "a.b_c"),
        ("https://example.com/we ird?name", "we-ird-name"),
        ("repo.git", "repo"),
    ] {
        assert_eq!(repository_name(url).as_deref(), Some(name), "{url}");
    }
}

#[test]
fn an_address_without_a_usable_name_has_none() {
    for url in [
        "",
        "/",
        "https://example.com/.git",
        "https://x/..",
        "https://x/--",
    ] {
        assert_eq!(repository_name(url), None, "{url:?}");
    }
}

#[test]
fn the_same_remote_ignores_the_final_slash_but_distinguishes_dot_git() {
    assert!(same_remote("https://x/a/b.git/", "https://x/a/b.git "));
    assert!(!same_remote("https://x/a/b.git", "https://x/a/b"));
    assert!(!same_remote("https://x/a/b", "https://x/a/c"));
}

#[test]
fn the_address_is_trimmed_and_an_option_or_a_space_is_refused() {
    assert_eq!(
        checked_url("  https://x/a.git\n").unwrap(),
        "https://x/a.git"
    );
    for url in ["", "-u", "--config=a=b", "a b", "a\tb"] {
        assert!(checked_url(url).is_err(), "{url:?}");
    }
}

#[test]
fn a_clone_that_does_not_finish_takes_its_folder_with_it() {
    let dir = tempfile::tempdir().unwrap();
    let partial = dir.path().join("partial");
    let guard = Partial::reserve(dir.path(), &partial).unwrap();
    fs::create_dir(partial.join("objects")).unwrap();
    drop(guard);
    assert!(!partial.exists());

    let kept = dir.path().join("kept");
    let mut guard = Partial::reserve(dir.path(), &kept).unwrap();
    guard.keep = true;
    drop(guard);
    assert!(kept.is_dir());
}

#[test]
fn cleanup_leaves_a_replacement_directory_alone() {
    let dir = tempfile::tempdir().unwrap();
    let destination = dir.path().join("repo");
    let guard = Partial::reserve(dir.path(), &destination).unwrap();
    fs::rename(&destination, dir.path().join("moved")).unwrap();
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("keep"), "precious").unwrap();

    drop(guard);

    assert_eq!(
        fs::read_to_string(destination.join("keep")).unwrap(),
        "precious"
    );
}
