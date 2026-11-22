//! A escrita da linha do tempo no disco, pela API pública do `trama-sync`, com o índice que a
//! importação devolve.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use std::collections::HashMap;
use std::fs;

use trama_sync::{PostponeReason, Postponed};

#[cfg(unix)]
#[test]
fn a_file_under_a_folder_that_became_a_symlink_is_not_deleted_through_it() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("checkout");
    fs::create_dir_all(root.join("pasta")).unwrap();
    fs::write(root.join("pasta/a.txt"), "a\n").unwrap();
    let index = trama_sync::import(&root, &[], &[]).unwrap().upserted;
    // Depois do último sync, a pasta vira um link para fora do checkout, com um arquivo igual.
    let outside = dir.path().join("fora");
    fs::create_dir(&outside).unwrap();
    fs::write(outside.join("a.txt"), "a\n").unwrap();
    fs::remove_dir_all(root.join("pasta")).unwrap();
    std::os::unix::fs::symlink(&outside, root.join("pasta")).unwrap();

    // A linha do tempo não tem mais o arquivo.
    let exported = trama_sync::export(&root, &[], &[], &index, &HashMap::new()).unwrap();

    assert_eq!(fs::read_to_string(outside.join("a.txt")).unwrap(), "a\n");
    assert!(exported.removed.is_empty(), "{:?}", exported.removed);
    assert_eq!(
        exported.postponed,
        [Postponed {
            path: "pasta/a.txt".to_owned(),
            reason: PostponeReason::ThroughLink {
                folder: "pasta".to_owned()
            },
        }]
    );
}
