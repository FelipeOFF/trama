#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::symlink;

use super::{scan, snapshot};

#[tokio::test]
async fn the_snapshot_observes_files_and_empty_directories_without_following_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    fs::create_dir(&root).unwrap();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("secret"), "outside").unwrap();
    symlink(&outside, root.join("link")).unwrap();
    fs::write(root.join("file"), "a").unwrap();
    let before = snapshot(root.clone()).await.unwrap();
    fs::write(outside.join("secret"), "changed outside the checkout").unwrap();
    assert_eq!(snapshot(root.clone()).await, Some(before));
    assert_eq!(fs::read_to_string(root.join("file")).unwrap(), "a");
    assert_eq!(snapshot(root.clone()).await, Some(before));

    fs::write(root.join("file"), "different content").unwrap();
    let edited = snapshot(root.clone()).await.unwrap();
    assert_ne!(edited, before);
    fs::create_dir(root.join("empty")).unwrap();
    let directory = snapshot(root.clone()).await.unwrap();
    assert_ne!(directory, edited);
    fs::remove_file(root.join("file")).unwrap();
    assert_ne!(snapshot(root.clone()).await.unwrap(), directory);
    assert_eq!(scan(&root.join("missing")), None);
}

#[test]
fn control_metadata_does_not_count_as_task_progress() {
    let dir = tempfile::tempdir().unwrap();
    let before = scan(dir.path()).unwrap();
    for name in [".git", ".jj", ".trama"] {
        fs::create_dir(dir.path().join(name)).unwrap();
        fs::write(dir.path().join(name).join("state"), "state").unwrap();
    }
    assert_eq!(scan(dir.path()), Some(before));
}
