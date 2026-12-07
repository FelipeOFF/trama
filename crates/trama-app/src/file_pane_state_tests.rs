use std::path::PathBuf;

use super::{StoredAxis, StoredChild, StoredItem, StoredLayout, StoredNode, VERSION};

fn leaf(paths: &[&str]) -> StoredNode {
    StoredNode::Leaf {
        items: paths
            .iter()
            .map(|path| StoredItem {
                root: Some(PathBuf::from("/checkout")),
                checkout: None,
                path: PathBuf::from(path),
            })
            .collect(),
        active: 9,
    }
}

#[test]
fn the_layout_reads_back_from_its_json() {
    let layout = StoredLayout {
        root: StoredNode::Split {
            axis: StoredAxis::Horizontal,
            children: vec![(leaf(&["a.rs"]), 0.3).into(), (leaf(&["b.rs"]), 0.7).into()],
        },
        active: 1,
    };
    let encoded = layout.encode().unwrap_or_else(|error| panic!("{error}"));
    let other_version = serde_json::json!({ "version": VERSION + 1, "layout": layout });
    assert_eq!(StoredLayout::decode(&encoded), Some(layout));
    assert_eq!(StoredLayout::decode(&other_version.to_string()), None);
    assert_eq!(StoredLayout::decode("not json"), None);
}

#[cfg(unix)]
#[test]
fn a_path_outside_the_json_format_returns_an_error() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt as _;

    let layout = StoredLayout {
        root: StoredNode::Leaf {
            items: vec![StoredItem {
                root: Some("/checkout".into()),
                checkout: None,
                path: OsString::from_vec(vec![0xff]).into(),
            }],
            active: 0,
        },
        active: 0,
    };
    assert!(layout.encode().is_err());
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
        [1., 1.]
    );
    let StoredNode::Leaf { active, .. } = &children[0].node else {
        panic!("a leaf");
    };
    assert_eq!(*active, 0, "the active tab is one the leaf has");
    assert_eq!(leaf(&[]).sanitized(), None);
}

#[test]
fn an_unattached_file_keeps_its_checkout() {
    let file = trama_app_file();
    let item = StoredItem::from(&file);
    assert_eq!(item.root, None);
    assert_eq!(item.file(), file);
}

fn trama_app_file() -> crate::file_tab::FileRef {
    crate::file_tab::FileRef::unattached("other".into(), PathBuf::from("x.rs"))
}
