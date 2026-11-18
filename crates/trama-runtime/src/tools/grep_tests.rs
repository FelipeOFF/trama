//! Uma entrada pode mudar depois de a caminhada reconhecer o arquivo regular.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::os::unix::fs::symlink;

use super::{Found, OutputMode, Regex, path};

#[test]
fn grep_does_not_read_a_walked_file_or_ancestor_replaced_with_an_external_symlink() {
    let regex = Regex::new(r"\bsecret\b").unwrap();
    for replace_parent in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("checkout");
        let outside = dir.path().join("outside");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(root.join("src/data.txt"), "inside").unwrap();
        fs::write(outside.join("data.txt"), "outside secret").unwrap();
        let target = path::resolve(&root, "src").unwrap();
        let file = target.entries(&target.real).unwrap().remove(0).path;

        if replace_parent {
            fs::rename(root.join("src"), root.join("old-src")).unwrap();
            symlink(&outside, root.join("src")).unwrap();
        } else {
            fs::remove_file(&file).unwrap();
            symlink(outside.join("data.txt"), &file).unwrap();
        }
        let mut found = Found::new(OutputMode::Lines, 50);
        found.search(&target, &file, &regex);

        assert_eq!(found.shown("secret"), "No matches for `secret`.");
    }
}
