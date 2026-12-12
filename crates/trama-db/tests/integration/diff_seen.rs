//! The files marked as seen in a thread's review diff (#207): they come back after the database
//! opens again, each with the revision it was marked on, and belong to their thread.

#![allow(clippy::unwrap_used)]

use std::path::PathBuf;

use trama_db::SeenFile;

use crate::common::env;

#[test]
fn seen_files_survive_a_reopen_and_belong_to_their_thread() {
    let mut env = env();
    let thread = env.thread();
    let other = env.thread();
    let checkout = env.opened.checkout.id;
    env.db
        .set_seen_files(
            thread.id,
            &[
                (
                    checkout,
                    PathBuf::from("src/b.rs"),
                    Some("rev-1".to_owned()),
                ),
                (checkout, PathBuf::from("a.txt"), Some("rev-2".to_owned())),
            ],
        )
        .unwrap();
    // Marking again keeps the newer revision; unmarking drops the file.
    env.db
        .set_seen_files(
            thread.id,
            &[
                (
                    checkout,
                    PathBuf::from("src/b.rs"),
                    Some("rev-3".to_owned()),
                ),
                (checkout, PathBuf::from("a.txt"), None),
            ],
        )
        .unwrap();
    env.reopen();

    assert_eq!(
        env.db.seen_files(thread.id).unwrap(),
        [SeenFile {
            checkout,
            path: PathBuf::from("src/b.rs"),
            revision: "rev-3".to_owned(),
        }]
    );
    assert_eq!(env.db.seen_files(other.id).unwrap(), []);
}
