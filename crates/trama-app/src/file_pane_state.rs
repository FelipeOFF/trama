//! What a thread keeps of its file pane (#201).
//!
//! As the reference's `StoredThreadState::pane_state` (`StoredFilePaneLayout`,
//! `StoredFilePaneNode`, `StoredFilePaneAxis`, `StoredPaneItem`): the splits with their shares,
//! each leaf's files and active tab, the active leaf and the zoom. It is kept as JSON, and it
//! comes back when the thread opens again, also after a restart.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::file_tab::FileRef;
use crate::pane_layout::Axis;

/// The version of the format; a kept state of another version is dropped.
pub const VERSION: u32 = 1;

/// The pane's layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredLayout {
    pub root: StoredNode,
    /// The active leaf, by its place among the leaves, left to right and top to bottom.
    pub active: usize,
    #[serde(default)]
    pub zoomed: bool,
}

/// A node of the splits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum StoredNode {
    Leaf {
        items: Vec<StoredItem>,
        active: usize,
    },
    Split {
        axis: StoredAxis,
        children: Vec<StoredChild>,
    },
}

/// A child of a split, with its share of the room.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredChild {
    pub node: StoredNode,
    pub share: f32,
}

impl From<(StoredNode, f32)> for StoredChild {
    fn from((node, share): (StoredNode, f32)) -> Self {
        Self { node, share }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StoredAxis {
    Horizontal,
    Vertical,
}

impl From<Axis> for StoredAxis {
    fn from(axis: Axis) -> Self {
        match axis {
            Axis::Horizontal => Self::Horizontal,
            Axis::Vertical => Self::Vertical,
        }
    }
}

impl From<StoredAxis> for Axis {
    fn from(axis: StoredAxis) -> Self {
        match axis {
            StoredAxis::Horizontal => Self::Horizontal,
            StoredAxis::Vertical => Self::Vertical,
        }
    }
}

/// A tab's file: in a local checkout, by its root, or in a checkout a link named that the thread
/// does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout: Option<String>,
    pub path: PathBuf,
}

impl From<&FileRef> for StoredItem {
    fn from(file: &FileRef) -> Self {
        Self {
            root: file.root().map(PathBuf::from),
            checkout: file.unattached_checkout().map(str::to_owned),
            path: file.path.clone(),
        }
    }
}

impl StoredItem {
    pub fn file(&self) -> FileRef {
        match &self.root {
            Some(root) => FileRef::local(root.clone(), self.path.clone()),
            None => {
                FileRef::unattached(self.checkout.clone().unwrap_or_default(), self.path.clone())
            }
        }
    }
}

impl StoredLayout {
    /// The JSON the thread keeps, with the format's version.
    pub fn encode(&self) -> String {
        serde_json::json!({ "version": VERSION, "layout": self }).to_string()
    }

    /// The layout the JSON holds; none when it is of another version or cannot be read.
    pub fn decode(json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
            layout: StoredLayout,
        }
        let versioned = serde_json::from_str::<Versioned>(json).ok()?;
        (versioned.version == VERSION).then_some(versioned.layout)
    }
}

impl StoredNode {
    /// The node without empty leaves, splits of one child or shares that are not positive; none
    /// when nothing is left.
    pub fn sanitized(&self) -> Option<Self> {
        match self {
            Self::Leaf { items, active } => (!items.is_empty()).then(|| Self::Leaf {
                items: items.clone(),
                active: (*active).min(items.len() - 1),
            }),
            Self::Split { axis, children } => {
                let mut kept: Vec<StoredChild> = children
                    .iter()
                    .filter_map(|child| {
                        let node = child.node.sanitized()?;
                        let share = if child.share.is_finite() && child.share > 0. {
                            child.share
                        } else {
                            1.
                        };
                        Some(StoredChild { node, share })
                    })
                    .collect();
                match kept.len() {
                    0 => None,
                    1 => kept.pop().map(|child| child.node),
                    _ => Some(Self::Split {
                        axis: *axis,
                        children: kept,
                    }),
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{StoredAxis, StoredChild, StoredItem, StoredLayout, StoredNode};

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
            zoomed: true,
        };
        assert_eq!(StoredLayout::decode(&layout.encode()), Some(layout));
        assert_eq!(StoredLayout::decode("{\"version\":0,\"layout\":{}}"), None);
        assert_eq!(StoredLayout::decode("not json"), None);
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
}
