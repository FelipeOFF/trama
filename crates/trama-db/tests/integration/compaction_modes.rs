//! The compaction modes of a thread (#180): a thread that never chose one has none, each thread
//! keeps its own, and deleting the thread takes them along.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::env;
use trama_db::{CompactionMode, CompactionModes, DbError};

#[test]
fn each_thread_keeps_its_own_modes_until_it_is_deleted() {
    let mut env = env();
    let first = env.thread();
    let second = env.thread();
    assert_eq!(
        env.db.compaction_modes(first.id).unwrap(),
        CompactionModes::default()
    );

    let off = CompactionModes {
        automatic: Some(false),
        soft: None,
    };
    env.db.set_compaction_modes(first.id, off).unwrap();
    let soft = CompactionModes {
        automatic: Some(false),
        soft: Some(true),
    };
    env.db.set_compaction_modes(first.id, soft).unwrap();

    assert_eq!(env.db.compaction_modes(first.id).unwrap(), soft);
    assert_eq!(
        env.db.compaction_modes(second.id).unwrap(),
        CompactionModes::default()
    );
    // Toggling starts from the default when the thread never chose the mode.
    let toggled = env
        .db
        .toggle_compaction_mode(second.id, CompactionMode::Automatic, true)
        .unwrap();
    assert_eq!(toggled.automatic, Some(false));
    let toggled = env
        .db
        .toggle_compaction_mode(second.id, CompactionMode::Soft, false)
        .unwrap();
    assert_eq!(
        toggled,
        CompactionModes {
            automatic: Some(false),
            soft: Some(true)
        }
    );
    let back = env
        .db
        .toggle_compaction_mode(second.id, CompactionMode::Soft, false)
        .unwrap();
    assert_eq!(back.soft, Some(false));
    env.db.delete_thread(first.id).unwrap();
    assert!(matches!(
        env.db.compaction_modes(first.id),
        Err(DbError::NotFound { .. })
    ));
    assert!(matches!(
        env.db.set_compaction_modes(first.id, soft),
        Err(DbError::NotFound { .. })
    ));
}
