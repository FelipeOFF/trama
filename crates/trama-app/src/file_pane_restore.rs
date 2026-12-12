//! What the thread keeps of its file pane, and the pane opening it again (#201), as the
//! reference's `restore_file_pane_layout`.
//!
//! Each kept tab opens again and reads its file. One whose file fails to open, or is still not
//! read after `RESTORE_TIMEOUT`, closes with a warning in the log and no message, as the
//! reference's `close_pane_item_restore`; then a leaf left without tabs goes and the other side of
//! its split takes its place, as `prune_empty_pane_leaves`. A pane left empty stays one empty
//! leaf.

use std::time::Duration;

use gpui::{App, Context, Entity, Window};

use super::{FilePane, FilePaneEvent, Leaf, LeafId, PaneItem};
use crate::file_pane_state::{Checkouts, StoredItem, StoredLayout, StoredNode};
use crate::file_tab::FileTab;
use crate::pane_layout::Node;

/// How long a kept tab has to read its file before it closes.
pub const RESTORE_TIMEOUT: Duration = Duration::from_secs(60);

impl FilePane {
    /// What the thread keeps of the pane: the leaves' files, by their checkout's id, their
    /// active tabs, the splits with their shares and the active leaf; none without tabs.
    pub fn stored(&self, checkouts: &Checkouts, cx: &App) -> Option<StoredLayout> {
        if self.is_empty() {
            return None;
        }
        let leaves = self.layout.leaves();
        Some(StoredLayout {
            root: self.stored_node(&self.layout, checkouts, cx),
            active: leaves
                .iter()
                .position(|leaf| *leaf == self.active)
                .unwrap_or(0),
        })
    }

    fn stored_node(&self, node: &Node<LeafId>, checkouts: &Checkouts, cx: &App) -> StoredNode {
        match node {
            Node::Leaf(leaf) => {
                // A tab of a recorded version (#205) is not kept: it comes back as the latest.
                let entry = &self.leaves[leaf];
                let kept: Vec<_> = entry
                    .tabs
                    .iter()
                    .enumerate()
                    .filter_map(|(index, item)| Some((index, item.file()?.read(cx))))
                    .filter(|(_, tab)| !tab.is_recorded())
                    .collect();
                let active = kept
                    .iter()
                    .position(|(index, _)| *index >= entry.active)
                    .unwrap_or(kept.len())
                    .min(kept.len().saturating_sub(1));
                StoredNode::Leaf {
                    items: kept
                        .iter()
                        .map(|(_, tab)| StoredItem::new(tab.file(), checkouts))
                        .collect(),
                    active,
                }
            }
            Node::Split { axis, children } => StoredNode::Split {
                axis: (*axis).into(),
                children: children
                    .iter()
                    .map(|(child, share)| (self.stored_node(child, checkouts, cx), *share).into())
                    .collect(),
            },
        }
    }

    /// Opens again what the thread kept, each tab reading its file; a tab whose checkout is no
    /// longer the thread's does not open.
    pub fn restore(
        &mut self,
        stored: &StoredLayout,
        checkouts: &Checkouts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(node) = stored.root.sanitized() else {
            return;
        };
        self.leaves.clear();
        self.layout = self.restored_node(&node, checkouts, window, cx);
        let leaves = self.layout.leaves();
        self.active = leaves.get(stored.active).copied().unwrap_or(leaves[0]);
        self.prune_empty_leaves();
        self.watch_restoring(cx);
        cx.notify();
    }

    fn restored_node(
        &mut self,
        node: &StoredNode,
        checkouts: &Checkouts,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Node<LeafId> {
        match node {
            StoredNode::Leaf { items, active } => {
                let id = LeafId(self.next_leaf);
                self.next_leaf += 1;
                let mut leaf = Leaf::new(cx);
                for (index, item) in items.iter().enumerate() {
                    let Some(file) = item.file(checkouts) else {
                        tracing::warn!(
                            path = %item.path.display(),
                            "a kept file tab did not open: its checkout is not the thread's"
                        );
                        continue;
                    };
                    let tab = self.new_tab(file, None, window, cx);
                    self.restoring.insert(tab.entity_id());
                    leaf.observers
                        .push(cx.observe(&tab, |this, tab, cx| this.restored(&tab, cx)));
                    let item = PaneItem::File(tab);
                    item.set_comment_view(
                        self.comment_view.as_ref().map(|(view, _)| view.clone()),
                        cx,
                    );
                    leaf.tabs.push(item);
                    if index < *active {
                        leaf.active = leaf.tabs.len();
                    }
                }
                leaf.active = leaf.active.min(leaf.tabs.len().saturating_sub(1));
                self.leaves.insert(id, leaf);
                Node::Leaf(id)
            }
            StoredNode::Split { axis, children } => Node::Split {
                axis: (*axis).into(),
                children: children
                    .iter()
                    .map(|child| {
                        let node = self.restored_node(&child.node, checkouts, window, cx);
                        (node, child.share)
                    })
                    .collect(),
            },
        }
    }

    /// Closes the kept tabs that failed already, and, after `RESTORE_TIMEOUT`, the ones that are
    /// still reading their files.
    fn watch_restoring(&mut self, cx: &mut Context<Self>) {
        let failed = self
            .leaves
            .values()
            .flat_map(|leaf| &leaf.tabs)
            .filter_map(PaneItem::file)
            .filter(|tab| tab.read(cx).failed())
            .cloned()
            .collect::<Vec<_>>();
        for tab in &failed {
            self.restored(tab, cx);
        }
        if self.restoring.is_empty() {
            return;
        }
        let timer = cx.background_executor().timer(RESTORE_TIMEOUT);
        self.restore_timeout = Some(cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |this, cx| {
                let loading = this
                    .leaves
                    .values()
                    .flat_map(|leaf| &leaf.tabs)
                    .filter_map(PaneItem::file)
                    .filter(|tab| {
                        this.restoring.contains(&tab.entity_id()) && tab.read(cx).is_loading()
                    })
                    .cloned()
                    .collect::<Vec<_>>();
                for tab in loading {
                    tracing::warn!(
                        path = %tab.read(cx).file().path.display(),
                        "a kept file tab did not open in time"
                    );
                    this.drop_restored_tab(&tab, cx);
                }
            })
            .ok();
        }));
    }

    /// A kept tab that read its file: one that failed closes.
    fn restored(&mut self, tab: &Entity<FileTab>, cx: &mut Context<Self>) {
        cx.notify();
        if tab.read(cx).failed() && self.restoring.contains(&tab.entity_id()) {
            tracing::warn!(
                path = %tab.read(cx).file().path.display(),
                "a kept file tab did not open"
            );
            self.drop_restored_tab(tab, cx);
        }
        if !tab.read(cx).is_loading() {
            self.restoring.remove(&tab.entity_id());
        }
    }

    /// Takes a kept tab that did not open out of its leaf, without a message, and the leaf out of
    /// the splits when it has no tab left.
    fn drop_restored_tab(&mut self, tab: &Entity<FileTab>, cx: &mut Context<Self>) {
        self.restoring.remove(&tab.entity_id());
        let Some((leaf, index)) = self.leaves.iter().find_map(|(id, leaf)| {
            leaf.tabs
                .iter()
                .position(|candidate| candidate.file() == Some(tab))
                .map(|index| (*id, index))
        }) else {
            return;
        };
        if let Some(entry) = self.leaves.get_mut(&leaf) {
            entry.remove_tab(index);
        }
        self.prune_empty_leaves();
        cx.emit(FilePaneEvent::Changed);
        cx.notify();
    }

    /// Takes the leaves without tabs out of the splits, as the reference's
    /// `prune_empty_pane_leaves`; the last leaf stays, empty.
    fn prune_empty_leaves(&mut self) {
        let empty = self
            .layout
            .leaves()
            .into_iter()
            .filter(|leaf| {
                self.leaves
                    .get(leaf)
                    .is_none_or(|entry| entry.tabs.is_empty())
            })
            .collect::<Vec<_>>();
        for leaf in empty {
            self.remove_leaf(leaf);
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::{AppContext as _, TestAppContext};

    use super::*;
    use crate::file_tab::FileRef;

    #[gpui::test]
    fn only_restored_tabs_expire_at_sixty_seconds(cx: &mut TestAppContext) {
        let pane = cx.new(|cx| FilePane::new("settings.json".into(), None, cx));
        pane.update(cx, |pane, cx| {
            let file = FileRef::local("/checkout".into(), "restored.txt".into());
            let tab = cx.new(|cx| FileTab::pending_for_test(file, cx));
            pane.restoring.insert(tab.entity_id());
            pane.push(pane.active, PaneItem::File(tab), None, cx);
            pane.watch_restoring(cx);
        });

        cx.executor().advance_clock(Duration::from_secs(59));
        assert_eq!(pane.read_with(cx, |pane, cx| pane.files(cx).len()), 1);

        let opened = FileRef::local("/checkout".into(), "opened.txt".into());
        pane.update(cx, |pane, cx| {
            let tab = cx.new(|cx| FileTab::pending_for_test(opened.clone(), cx));
            pane.push(pane.active, PaneItem::File(tab), None, cx);
        });
        cx.executor().advance_clock(Duration::from_secs(1));
        cx.run_until_parked();
        assert_eq!(pane.read_with(cx, FilePane::files), [opened]);
    }
}
