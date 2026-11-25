//! The app without an account (L14): the local person from `git config`.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::process::Command;

use trama_app::account::{AccountProvider, FALLBACK_NAME, LocalAccount, SIGN_IN_NOTE, initials};

fn git(dir: &std::path::Path, args: &[&str]) {
    let status = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[test]
fn the_local_account_takes_the_name_from_git_config() {
    let dir = tempfile::tempdir().unwrap();
    git(dir.path(), &["init", "--quiet"]);
    git(dir.path(), &["config", "user.name", "Ana Maria Souza"]);

    let account = LocalAccount::from_git_config(dir.path());

    assert_eq!(account.display_name(), "Ana Maria Souza");
    assert_eq!(initials(&account.display_name()), "AS");
}

#[test]
fn a_directory_git_cannot_read_gives_the_fallback_name() {
    let dir = tempfile::tempdir().unwrap();

    let account = LocalAccount::from_git_config(&dir.path().join("missing"));

    assert_eq!(account.display_name(), FALLBACK_NAME);
}

#[test]
fn without_an_account_sign_in_is_off_and_there_is_no_organization() {
    let account = LocalAccount::named("Felipe Oliveira");

    assert!(!account.can_sign_in());
    assert_eq!(account.sign_in_note().as_deref(), Some(SIGN_IN_NOTE));
    assert_eq!(account.organization(), None);
}

#[test]
fn the_initials_come_from_the_first_and_last_names() {
    assert_eq!(initials("felipe de oliveira"), "FO");
    assert_eq!(initials("Cher"), "C");
    assert_eq!(initials("  "), "");
}
