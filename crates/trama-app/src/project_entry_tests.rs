// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::{Path, PathBuf};

use super::{
    Checkout, EntryError, EntryKind, Operation, new_entry_path, renamed_path, typed_entry,
};

fn checkout() -> (tempfile::TempDir, Checkout) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(root.join("README.md"), "# readme\n").unwrap();
    (
        dir,
        Checkout {
            root,
            workspace: None,
        },
    )
}

fn named(checkout: &Checkout, parent: &str, name: &str) -> Result<PathBuf, EntryError> {
    new_entry_path(&checkout.root, Path::new(parent), name)
}

#[test]
fn a_new_name_gives_the_path_in_the_folder_with_the_folders_between() {
    let (_dir, checkout) = checkout();
    assert_eq!(
        named(&checkout, "src", "lib.rs"),
        Ok(PathBuf::from("src/lib.rs"))
    );
    assert_eq!(
        named(&checkout, "", "docs/guide/intro.md"),
        Ok(PathBuf::from("docs/guide/intro.md"))
    );
}

#[test]
fn a_new_name_is_refused_with_the_references_errors() {
    let (_dir, checkout) = checkout();
    let refused = |parent: &str, name: &str| named(&checkout, parent, name).unwrap_err();
    assert_eq!(refused("", "a\\b"), EntryError::Backslash);
    assert_eq!(refused("", "/etc"), EntryError::AbsolutePath);
    for name in ["", "a//b", "./a", "a/..", "a/"] {
        assert_eq!(refused("", name), EntryError::InvalidSegment, "{name:?}");
    }
    assert_eq!(
        refused("src", "main.rs"),
        EntryError::AlreadyExists("src/main.rs".to_owned())
    );
    assert_eq!(
        refused("", "README.md/notes.md"),
        EntryError::ParentIsNotDirectory("README.md".to_owned())
    );
    assert_eq!(
        refused("", "readme.md"),
        EntryError::CaseConflict {
            name: "readme.md".to_owned(),
            existing: "README.md".to_owned(),
        }
    );
    assert_eq!(
        refused("", ".git/hooks/x"),
        EntryError::VcsMetadata(".git/hooks/x".to_owned())
    );
}

#[test]
fn each_error_reads_as_the_references() {
    let texts = [
        (EntryError::Backslash, "Names can't contain “\\”."),
        (EntryError::AbsolutePath, "Names can't start with “/”."),
        (
            EntryError::InvalidSegment,
            "Path segments can't be empty, “.”, or “..”.",
        ),
        (
            EntryError::AlreadyExists("a.txt".to_owned()),
            "“a.txt” already exists.",
        ),
        (
            EntryError::ParentIsNotDirectory("a.txt".to_owned()),
            "“a.txt” is a file, so it can't contain other entries.",
        ),
        (
            EntryError::CaseConflict {
                name: "a.txt".to_owned(),
                existing: "A.txt".to_owned(),
            },
            "“a.txt” differs only in letter case from the existing “A.txt”.",
        ),
        (
            EntryError::VcsMetadata(".git/x".to_owned()),
            "“.git/x” is inside version-control metadata.",
        ),
        (EntryError::InvalidFilename, "Enter a filename, not a path."),
        (
            EntryError::RenameSourceChanged("a.txt".to_owned()),
            "The original file is no longer at “a.txt”.",
        ),
        (
            EntryError::WorktreeUnavailable,
            "This project is no longer loaded.",
        ),
        (
            EntryError::WriteFailed {
                operation: Operation::CreateFolder,
                path: "docs".to_owned(),
            },
            "Couldn't create the folder “docs”.",
        ),
    ];
    for (error, text) in texts {
        assert_eq!(error.to_string(), text);
    }
}

#[test]
fn what_the_person_typed_is_trimmed_and_a_final_slash_makes_a_folder() {
    assert_eq!(typed_entry("  ", EntryKind::File), None);
    assert_eq!(
        typed_entry(" notes.md ", EntryKind::File),
        Some(("notes.md".to_owned(), EntryKind::File))
    );
    assert_eq!(
        typed_entry("docs/", EntryKind::File),
        Some(("docs".to_owned(), EntryKind::Folder))
    );
}

#[test]
fn a_rename_takes_a_name_in_the_same_folder() {
    let (_dir, checkout) = checkout();
    let root = &checkout.root;
    let from = Path::new("src/main.rs");
    assert_eq!(
        renamed_path(root, from, "app.rs"),
        Ok(PathBuf::from("src/app.rs"))
    );
    assert_eq!(
        renamed_path(root, from, "main.rs"),
        Ok(PathBuf::from("src/main.rs"))
    );
    assert_eq!(
        renamed_path(root, from, "MAIN.rs"),
        Ok(PathBuf::from("src/MAIN.rs")),
        "a change of letter case is not a conflict with itself"
    );
    assert_eq!(
        renamed_path(root, from, "a/b.rs"),
        Err(EntryError::InvalidFilename)
    );
    assert_eq!(
        renamed_path(root, from, ""),
        Err(EntryError::InvalidFilename)
    );
    assert_eq!(
        renamed_path(root, Path::new("README.md"), "src"),
        Err(EntryError::AlreadyExists("src".to_owned()))
    );
    assert_eq!(
        renamed_path(root, Path::new("gone.txt"), "here.txt"),
        Err(EntryError::RenameSourceChanged("gone.txt".to_owned()))
    );
}

#[test]
fn the_changes_reach_the_disk() {
    let (_dir, checkout) = checkout();
    let root = checkout.root.clone();
    checkout
        .create(Path::new("docs/guide.md"), EntryKind::File)
        .unwrap();
    assert_eq!(fs::read_to_string(root.join("docs/guide.md")).unwrap(), "");
    checkout
        .create(Path::new("empty"), EntryKind::Folder)
        .unwrap();
    assert!(root.join("empty").is_dir());

    checkout
        .rename(Path::new("src/main.rs"), Path::new("src/app.rs"))
        .unwrap();
    assert!(!root.join("src/main.rs").exists());
    assert_eq!(
        fs::read_to_string(root.join("src/app.rs")).unwrap(),
        "fn main() {}\n"
    );

    checkout.delete(Path::new("src")).unwrap();
    assert!(!root.join("src").exists());
    checkout.delete(Path::new("README.md")).unwrap();
    assert!(!root.join("README.md").exists());
}

#[test]
fn rename_does_not_recreate_a_source_folder_moved_while_waiting() {
    let (_dir, checkout) = checkout();
    let from = Path::new("src/main.rs");
    let to = renamed_path(&checkout.root, from, "app.rs").unwrap();
    checkout
        .rename(Path::new("src"), Path::new("moved"))
        .unwrap();

    assert!(checkout.rename(from, &to).is_err());
    assert!(checkout.root.join("moved/main.rs").is_file());
    assert!(!checkout.root.join("src").exists());
}

#[test]
fn a_change_never_replaces_an_entry_nor_reaches_version_control() {
    let (_dir, checkout) = checkout();
    let refused = checkout
        .rename(Path::new("README.md"), Path::new("src"))
        .unwrap_err();
    assert!(
        matches!(
            refused,
            EntryError::WriteFailed {
                operation: Operation::Rename,
                ..
            }
        ),
        "{refused:?}"
    );
    assert!(
        checkout
            .create(Path::new("README.md"), EntryKind::File)
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(checkout.root.join("README.md")).unwrap(),
        "# readme\n"
    );
    fs::create_dir(checkout.root.join(".git")).unwrap();
    assert!(
        checkout
            .create(Path::new(".git/x"), EntryKind::File)
            .is_err()
    );
    assert!(!checkout.root.join(".git/x").exists());
    assert!(
        checkout
            .rename(Path::new(".git"), Path::new("metadata"))
            .is_err()
    );
    assert!(checkout.rename(Path::new("src"), Path::new(".JJ")).is_err());
    assert!(checkout.root.join(".git").is_dir());
    assert!(checkout.root.join("src").is_dir());
}

#[test]
fn rename_refuses_an_existing_hard_link_as_its_destination() {
    let (_dir, checkout) = checkout();
    let from = Path::new("README.md");
    let to = Path::new("other.md");
    fs::hard_link(checkout.root.join(from), checkout.root.join(to)).unwrap();

    assert!(checkout.rename(from, to).is_err());
    assert!(checkout.root.join(from).is_file());
    assert!(checkout.root.join(to).is_file());
}

#[test]
fn a_link_is_deleted_without_its_target() {
    let (dir, checkout) = checkout();
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("kept.txt"), "kept\n").unwrap();
    std::os::unix::fs::symlink(outside.path(), checkout.root.join("link")).unwrap();

    checkout.delete(Path::new("link")).unwrap();

    assert!(fs::symlink_metadata(checkout.root.join("link")).is_err());
    assert!(outside.path().join("kept.txt").exists());
    drop(dir);
}

#[test]
fn a_folder_without_write_permission_cannot_change() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, checkout) = checkout();
    assert!(checkout.can_change(Path::new("")));
    assert!(checkout.can_change(Path::new("src")));
    let folder = checkout.root.join("src");
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o555)).unwrap();
    assert!(!checkout.can_change(Path::new("src")));
    fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir(checkout.root.join(".git")).unwrap();
    assert!(!checkout.can_change(Path::new(".git")));
}
