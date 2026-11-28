//! The login shell's `PATH` for the app the Dock or the Finder opens (#157), with a fake shell in
//! the test's folder, never the person's.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};

use trama_app::login_path::{login_path, wanted};

fn fake_shell(dir: &Path, script: &str) -> PathBuf {
    let shell = dir.join("fake-shell");
    std::fs::write(&shell, format!("#!/bin/sh\n{script}\n")).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    shell
}

fn path_of(shell: &Path) -> Option<std::ffi::OsString> {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap()
        .block_on(login_path(shell))
}

#[test]
fn only_the_app_outside_a_terminal_takes_the_login_path_and_only_once() {
    assert!(wanted(false, false));
    assert!(!wanted(true, false), "a terminal already gave its PATH");
    assert!(
        !wanted(false, true),
        "the app already started again with it"
    );
}

#[test]
fn the_path_is_the_one_the_login_shell_sets_up_after_its_profile() {
    let dir = tempfile::tempdir().unwrap();
    let shell = fake_shell(
        dir.path(),
        "echo 'noise from the profile'\nprintf '%s' __TRAMA_LOGIN_SHELL_ENVIRONMENT__\n\
         printf 'HOME=/nowhere\\000PATH=/opt/fake/bin:/usr/bin\\000'",
    );

    assert_eq!(path_of(&shell), Some("/opt/fake/bin:/usr/bin".into()));
}

#[test]
fn a_shell_that_fails_or_gives_no_path_leaves_the_path_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(path_of(&fake_shell(dir.path(), "exit 3")), None);
    let other = tempfile::tempdir().unwrap();
    let silent = fake_shell(
        other.path(),
        "printf '%s' __TRAMA_LOGIN_SHELL_ENVIRONMENT__\nprintf 'HOME=/nowhere\\000'",
    );
    assert_eq!(path_of(&silent), None);
}
