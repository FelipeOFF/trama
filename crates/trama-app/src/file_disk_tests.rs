#![allow(clippy::unwrap_used)]

use std::io::ErrorKind;
use std::path::PathBuf;

use super::{FileDisk, Saved};

#[test]
fn a_successful_save_keeps_its_reservation_until_the_caller_can_record_authorship() {
    let checkout = tempfile::tempdir().unwrap();
    let root = checkout.path();
    let path = PathBuf::from("notes.txt");
    std::fs::write(root.join(&path), "before\n").unwrap();
    let disk = FileDisk {
        root: root.to_path_buf(),
        path,
        workspace: None,
        limit: 1024,
    };
    let competing = trama_tools::path::resolve(root, ".").unwrap();
    let saved = disk.save("before\n", "after\n".to_owned(), |text| {
        assert_eq!(text, "after\n");
        assert_eq!(
            std::fs::read_to_string(root.join("notes.txt")).unwrap(),
            text
        );
        assert_eq!(
            competing.try_lock().unwrap_err().kind(),
            ErrorKind::WouldBlock
        );
    });
    assert!(matches!(saved, Saved::Written(_)));
    competing.try_lock().unwrap();
}
