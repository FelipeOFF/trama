// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

fn marker() -> Marker {
    Marker {
        workspace: WorkspaceId::new(),
        checkout: CheckoutId::new(),
    }
}

#[test]
fn a_written_marker_is_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let marker = marker();
    write(dir.path(), marker, Kind::Workspace).unwrap();
    assert_eq!(read(dir.path()).map(|found| found.marker), Some(marker));
}

#[test]
fn the_marker_is_ignored_by_git_and_other_rules_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir(dir.path().join(DIR)).unwrap();
    fs::write(dir.path().join(DIR).join(".gitignore"), "cache/").unwrap();
    write(dir.path(), marker(), Kind::Workspace).unwrap();
    write(dir.path(), marker(), Kind::Checkout).unwrap();
    let gitignore = fs::read_to_string(dir.path().join(DIR).join(".gitignore")).unwrap();
    assert_eq!(gitignore, "cache/\ncheckout.local.json\n");
}

#[test]
fn the_marker_says_whether_its_folder_is_the_root_of_a_workspace() {
    let dir = tempfile::tempdir().unwrap();
    for kind in [Kind::Workspace, Kind::Checkout] {
        let marker = marker();
        write(dir.path(), marker, kind).unwrap();
        assert_eq!(
            read(dir.path()),
            Some(Found {
                marker,
                kind: Some(kind)
            })
        );
    }
}

#[test]
fn a_marker_written_by_m1_is_read_without_a_kind() {
    let dir = tempfile::tempdir().unwrap();
    let marker = marker();
    fs::create_dir(dir.path().join(DIR)).unwrap();
    let m1 = format!(
        r#"{{"version": 1, "workspace_id": "{}", "checkout_id": "{}"}}"#,
        marker.workspace, marker.checkout
    );
    fs::write(path(dir.path()), m1).unwrap();
    assert_eq!(read(dir.path()), Some(Found { marker, kind: None }));
}

#[test]
fn a_missing_or_broken_marker_reads_as_none() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(read(dir.path()), None);
    fs::create_dir(dir.path().join(DIR)).unwrap();
    fs::write(path(dir.path()), "{ not json").unwrap();
    assert_eq!(read(dir.path()), None);
}
