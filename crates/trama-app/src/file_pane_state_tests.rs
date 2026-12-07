use std::path::PathBuf;

use trama_core::CheckoutId;

use super::{
    Checkouts, StoredAxis, StoredChild, StoredItem, StoredLayout, StoredNode, StoredState, VERSION,
};
use crate::file_tab::FileRef;

fn item(path: &str) -> StoredItem {
    StoredItem {
        checkout_id: None,
        root: Some(PathBuf::from("/checkout")),
        link_checkout: None,
        path: PathBuf::from(path),
    }
}

fn leaf(paths: &[&str]) -> StoredNode {
    StoredNode::Leaf {
        items: paths.iter().map(|path| item(path)).collect(),
        active: 9,
    }
}

fn layout() -> StoredLayout {
    StoredLayout {
        root: StoredNode::Split {
            axis: StoredAxis::Horizontal,
            children: vec![(leaf(&["a.rs"]), 0.3).into(), (leaf(&["b.rs"]), 0.7).into()],
        },
        active: 1,
    }
}

#[test]
fn the_state_reads_back_from_its_json() {
    let state = StoredState {
        layout: Some(layout()),
        thread_width: Some(512.),
    };
    let encoded = state.encode().unwrap_or_else(|error| panic!("{error}"));
    let other_version = serde_json::json!({ "version": VERSION + 1, "layout": layout() });
    assert_eq!(StoredState::decode(&encoded), Some(state));
    assert_eq!(StoredState::decode(&other_version.to_string()), None);
    assert_eq!(StoredState::decode("not json"), None);
    let width_only = StoredState {
        layout: None,
        thread_width: Some(400.),
    };
    let encoded = width_only
        .encode()
        .unwrap_or_else(|error| panic!("{error}"));
    assert_eq!(StoredState::decode(&encoded), Some(width_only));
    assert!(StoredState::default().is_empty());
}

#[test]
fn version_one_reads_with_its_folders_and_links() {
    let json = serde_json::json!({
        "version": 1,
        "layout": {
            "root": { "kind": "leaf", "active": 0, "items": [
                { "root": "/checkout", "path": "a.rs" },
                { "checkout": "other", "path": "b.rs" },
            ] },
            "active": 0,
        },
    });
    let state = StoredState::decode(&json.to_string()).unwrap_or_else(|| panic!("version 1"));
    assert_eq!(state.thread_width, None);
    let Some(StoredLayout {
        root: StoredNode::Leaf { items, .. },
        ..
    }) = state.layout
    else {
        panic!("a leaf");
    };
    let checkouts = Checkouts::default();
    assert_eq!(
        items[0].file(&checkouts),
        Some(FileRef::local("/checkout".into(), "a.rs".into()))
    );
    assert_eq!(
        items[1].file(&checkouts),
        Some(FileRef::unattached("other".into(), "b.rs".into()))
    );
}

#[test]
fn a_file_of_the_threads_checkout_is_kept_by_the_checkouts_id() {
    let id = CheckoutId::new();
    let file = FileRef::local("/old/place".into(), "src/main.rs".into());
    let item = StoredItem::new(
        &file,
        &Checkouts {
            entries: vec![(id, "/old/place".into())],
            workspace_root: None,
        },
    );
    assert_eq!(item.checkout_id, Some(id));
    assert_eq!(item.root, None, "not the folder");
    // The checkout moved: the file opens in its new folder.
    let moved = Checkouts {
        entries: vec![(id, "/new/place".into())],
        workspace_root: None,
    };
    assert_eq!(
        item.file(&moved),
        Some(FileRef::local("/new/place".into(), "src/main.rs".into()))
    );
    assert_eq!(
        item.file(&Checkouts::default()),
        None,
        "no longer the thread's"
    );
    // A folder that is none of the thread's checkouts is kept as it is.
    let other = StoredItem::new(&file, &Checkouts::default());
    assert_eq!(other.root, Some(PathBuf::from("/old/place")));
    assert_eq!(other.file(&Checkouts::default()), Some(file));
}

#[cfg(unix)]
#[test]
fn a_path_outside_the_json_format_returns_an_error() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;

    let state = StoredState {
        layout: Some(StoredLayout {
            root: StoredNode::Leaf {
                items: vec![StoredItem {
                    path: OsString::from_vec(vec![0xff]).into(),
                    ..item("x")
                }],
                active: 0,
            },
            active: 0,
        }),
        thread_width: None,
    };
    assert!(state.encode().is_err());
}

#[test]
fn sanitizing_drops_empty_leaves_and_bad_shares() {
    let node = StoredNode::Split {
        axis: StoredAxis::Vertical,
        children: vec![
            (leaf(&[]), 1.).into(),
            StoredChild {
                node: StoredNode::Split {
                    axis: StoredAxis::Horizontal,
                    children: vec![
                        (leaf(&["a.rs"]), f32::NAN).into(),
                        (leaf(&["b.rs"]), -1.).into(),
                    ],
                },
                share: 2.,
            },
        ],
    };
    let Some(StoredNode::Split { axis, children }) = node.sanitized() else {
        panic!("the inner split is left");
    };
    assert_eq!(axis, StoredAxis::Horizontal);
    assert_eq!(
        children.iter().map(|child| child.share).collect::<Vec<_>>(),
        [0.5, 0.5]
    );
    let StoredNode::Leaf { active, .. } = &children[0].node else {
        panic!("a leaf");
    };
    assert_eq!(*active, 0, "the active tab is one the leaf has");
    assert_eq!(leaf(&[]).sanitized(), None);
}

#[test]
fn a_restored_split_keeps_each_side_between_a_tenth_and_nine_tenths() {
    let node = StoredNode::Split {
        axis: StoredAxis::Horizontal,
        children: vec![
            (leaf(&["a.rs"]), 0.01).into(),
            (leaf(&["b.rs"]), 0.99).into(),
        ],
    };
    let Some(StoredNode::Split { children, .. }) = node.sanitized() else {
        panic!("a split");
    };
    let shares = children.iter().map(|child| child.share).collect::<Vec<_>>();
    assert!(
        (shares[0] - 0.1).abs() < 1e-6 && (shares[1] - 0.9).abs() < 1e-6,
        "{shares:?}"
    );
}

#[test]
fn restoring_three_children_keeps_their_normalized_shares_after_another_restore() {
    let node = StoredNode::Split {
        axis: StoredAxis::Horizontal,
        children: vec![
            (leaf(&["a.rs"]), 0.99).into(),
            (leaf(&["b.rs"]), 0.005).into(),
            (leaf(&["c.rs"]), 0.005).into(),
        ],
    };
    let Some(first) = node.sanitized() else {
        panic!("a split");
    };
    let Some(StoredNode::Split { children, .. }) = first.sanitized() else {
        panic!("a split after restoring again");
    };
    assert_eq!(first.sanitized(), Some(first));
    let total: f32 = children.iter().map(|child| child.share).sum();
    for (child, expected) in children.iter().zip([0.8, 0.1, 0.1]) {
        assert!((child.share / total - expected).abs() < 1e-6);
    }
}
