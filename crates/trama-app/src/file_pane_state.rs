//! What a thread keeps of its file pane (#201).
//!
//! As the reference's `StoredThreadState::pane_state` (`StoredFilePaneLayout`,
//! `StoredFilePaneNode`, `StoredFilePaneAxis`, `StoredPaneItem`): the splits with their shares,
//! each leaf's files and active tab and the active leaf, with the thread's width beside the pane.
//! It comes back when the thread opens again, also after a restart. The zoom and the fold only
//! apply to the current session.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trama_core::CheckoutId;

use crate::file_tab::FileRef;
use crate::pane_layout::Axis;

/// The version of the format. Version 1 named a tab's checkout by its folder; it still reads, and
/// the thread keeps it again in this version once its pane opens.
pub const VERSION: u32 = 2;

/// What the thread keeps: the pane's layout, if it has tabs, and the thread's width beside it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct StoredState {
    pub layout: Option<StoredLayout>,
    /// The thread's width beside the file pane, in pixels, as the person dragged the divider;
    /// none for the automatic one.
    pub thread_width: Option<f32>,
}

/// The pane's layout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StoredLayout {
    pub root: StoredNode,
    /// The active leaf, by its place among the leaves, left to right and top to bottom.
    pub active: usize,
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

/// The thread's checkouts, by id and folder: its own, the attached projects' and the members of
/// virtual workspaces.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checkouts {
    pub entries: Vec<(CheckoutId, PathBuf)>,
    pub workspace_root: Option<PathBuf>,
}

impl Checkouts {
    /// Remembers the checkout for tabs opened before a project was detached or moved.
    pub(crate) fn remember(&mut self, id: CheckoutId, root: &Path) {
        match self.entries.iter_mut().find(|(_, folder)| folder == root) {
            Some((known, _)) => *known = id,
            None => self.entries.push((id, root.to_path_buf())),
        }
    }

    fn id_of(&self, root: &Path) -> Option<CheckoutId> {
        self.entries
            .iter()
            .find(|(_, folder)| folder == root)
            .map(|(id, _)| *id)
    }

    fn root_of(&self, id: CheckoutId) -> Option<&Path> {
        self.entries
            .iter()
            .find(|(checkout, _)| *checkout == id)
            .map(|(_, root)| root.as_path())
    }
}

/// A tab's file.
///
/// In one of the thread's checkouts, by its id, as the reference names it by its
/// `worktree_label`, so it survives the checkout moving; in another folder, by the folder (also
/// version 1's way); or in a checkout a link named that the thread does not have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoredItem {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkout_id: Option<CheckoutId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none", alias = "checkout")]
    pub link_checkout: Option<String>,
    pub path: PathBuf,
}

impl StoredItem {
    pub fn new(file: &FileRef, checkouts: &Checkouts) -> Self {
        let checkout_id = file.root().and_then(|root| checkouts.id_of(root));
        Self {
            checkout_id,
            root: file
                .root()
                .filter(|_| checkout_id.is_none())
                .map(PathBuf::from),
            link_checkout: file.unattached_checkout().map(str::to_owned),
            path: file.path.clone(),
        }
    }

    /// The tab's file; none when its checkout is no longer the thread's.
    pub fn file(&self, checkouts: &Checkouts) -> Option<FileRef> {
        if let Some(id) = self.checkout_id {
            let root = checkouts.root_of(id)?;
            return Some(FileRef::local(root.to_path_buf(), self.path.clone()));
        }
        Some(match (&self.root, &self.link_checkout) {
            (Some(root), _) => FileRef::local(root.clone(), self.path.clone()),
            (None, link) => {
                FileRef::unattached(link.clone().unwrap_or_default(), self.path.clone())
            }
        })
    }
}

impl StoredState {
    /// The JSON the thread keeps, with the format's version.
    pub fn encode(&self) -> Result<String, serde_json::Error> {
        #[derive(Serialize)]
        struct Versioned<'a> {
            version: u32,
            layout: &'a Option<StoredLayout>,
            thread_width: Option<f32>,
        }
        serde_json::to_string(&Versioned {
            version: VERSION,
            layout: &self.layout,
            thread_width: self.thread_width,
        })
    }

    /// The state the JSON holds, also of version 1, which kept only the layout; none when it is
    /// of another version or cannot be read.
    pub fn decode(json: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct Versioned {
            version: u32,
            #[serde(default)]
            layout: Option<StoredLayout>,
            #[serde(default)]
            thread_width: Option<f32>,
        }
        let versioned = serde_json::from_str::<Versioned>(json).ok()?;
        match versioned.version {
            1 => Some(Self {
                layout: versioned.layout,
                thread_width: None,
            }),
            VERSION => Some(Self {
                layout: versioned.layout,
                thread_width: versioned.thread_width.filter(|width| width.is_finite()),
            }),
            _ => None,
        }
    }

    /// Whether there is nothing to keep.
    pub const fn is_empty(&self) -> bool {
        self.layout.is_none() && self.thread_width.is_none()
    }

    /// Updates paths in every split, preserving the stored layout and active tabs.
    pub(crate) fn follow_rename(
        &mut self,
        checkouts: &[CheckoutId],
        root: &Path,
        from: &Path,
        to: &Path,
    ) -> bool {
        self.layout.as_mut().is_some_and(|layout| {
            layout.root.update_items(&mut |item| {
                let belongs = item.checkout_id.map_or_else(
                    || {
                        item.root
                            .as_deref()
                            .is_some_and(|folder| crate::project_panel::same_folder(folder, root))
                    },
                    |id| checkouts.contains(&id),
                );
                if belongs && let Ok(rest) = item.path.strip_prefix(from) {
                    item.path = to.join(rest);
                    return true;
                }
                false
            })
        })
    }
}

impl StoredNode {
    fn update_items(&mut self, update: &mut impl FnMut(&mut StoredItem) -> bool) -> bool {
        let mut changed = false;
        match self {
            Self::Leaf { items, .. } => {
                for item in items {
                    changed |= update(item);
                }
            }
            Self::Split { children, .. } => {
                for child in children {
                    changed |= child.node.update_items(update);
                }
            }
        }
        changed
    }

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
                clamp_shares(&mut kept);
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

/// Keeps each child's part of its split between `MIN_SHARE` and `1 - MIN_SHARE`, as the
/// reference's restore keeps a split's ratio between 0.1 and 0.9.
fn clamp_shares(children: &mut [StoredChild]) {
    use crate::pane_layout::MIN_SHARE;
    if children.len() < 2 {
        return;
    }
    let total: f64 = children.iter().map(|child| f64::from(child.share)).sum();
    let smallest = children
        .iter()
        .map(|child| f64::from(child.share) / total)
        .fold(1., f64::min);
    #[expect(
        clippy::cast_precision_loss,
        reason = "the number of visible splits is small"
    )]
    let equal = 1. / children.len() as f64;
    let minimum = f64::from(MIN_SHARE).min(equal);
    // Move the shares towards an even split only as far as the smallest one needs.
    let blend = if smallest < minimum {
        (minimum - smallest) / (equal - smallest)
    } else {
        0.
    };
    for child in children {
        let share = f64::from(child.share) / total;
        #[expect(clippy::cast_possible_truncation, reason = "shares are stored as f32")]
        {
            child.share = share.mul_add(1. - blend, equal * blend) as f32;
        }
    }
}

#[cfg(test)]
#[path = "file_pane_state_tests.rs"]
mod tests;
