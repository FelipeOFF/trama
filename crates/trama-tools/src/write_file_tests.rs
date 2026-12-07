#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ffi::OsStr;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use rustix::fd::OwnedFd;
use rustix::fs::{Mode, OFlags};

use super::{Temporary, replace};

fn directory(path: &Path) -> OwnedFd {
    rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .unwrap()
}

#[test]
fn private_contents_stay_private_during_a_failed_write_and_the_original_survives() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("private.txt");
    fs::write(&path, "original secret").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();

    let result = replace(
        directory(root.path()),
        OsStr::new("private.txt"),
        false,
        None,
        |file| {
            assert_eq!(
                file.metadata()?.permissions().mode() & 0o077,
                0,
                "temporary exposed private content"
            );
            file.write_all(b"new secret")?;
            Err(io::Error::other("simulated full disk"))
        },
    );

    assert!(result.is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), "original secret");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn a_change_during_preparation_keeps_the_replacement_from_the_other_writer() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("document.txt");
    fs::write(&path, "base").unwrap();

    let saved = replace(
        directory(root.path()),
        OsStr::new("document.txt"),
        false,
        Some(b"base"),
        |file| {
            file.write_all(b"editor")?;
            fs::write(&path, "other writer")
        },
    )
    .unwrap();

    assert!(!saved);
    assert_eq!(fs::read_to_string(&path).unwrap(), "other writer");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}

#[test]
fn committing_a_temporary_relinquishes_its_old_name() {
    let root = tempfile::tempdir().unwrap();
    let mut temporary =
        Temporary::create(directory(root.path()), Mode::from_raw_mode(0o600)).unwrap();
    temporary.file.write_all(b"committed").unwrap();
    let previous = root.path().join(&temporary.name);
    temporary.commit(OsStr::new("done.txt"), true).unwrap();
    fs::write(&previous, "another owner's file").unwrap();

    drop(temporary);

    assert_eq!(
        fs::read_to_string(previous).unwrap(),
        "another owner's file"
    );
    assert_eq!(
        fs::read_to_string(root.path().join("done.txt")).unwrap(),
        "committed"
    );
}

#[test]
fn a_file_removed_during_preparation_is_not_created_again() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("document.txt");
    fs::write(&path, "base").unwrap();

    let error = replace(
        directory(root.path()),
        OsStr::new("document.txt"),
        false,
        Some(b"base"),
        |file| {
            file.write_all(b"editor")?;
            fs::remove_file(&path)
        },
    )
    .unwrap_err();

    assert_eq!(error.kind(), io::ErrorKind::NotFound);
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}
