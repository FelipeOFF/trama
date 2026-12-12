//! The file pane (#200, #201): the column between the thread and the right-side drawer where files
//! open in tabs, as the reference's `Pane`, with the tabs in the title bar's strip (image 7).
//!
//! The column is a tree of splits (`pane_layout`), as the reference's `FilePaneLayoutNode`: each
//! leaf has its own tabs and its "Split Pane" button; the zoom shows once, at the top right. A file
//! opens in a tab of the active leaf, or activates the tab that already has it there. The tab's
//! menu splits and closes as the reference's `build_tab_context_menu`, and a split opens a copy of
//! the tab. Dragging a tab onto another of its leaf moves it there, and onto the edge of a leaf
//! splits it (#201). Taking the last tab out of a leaf closes the leaf; out of the last leaf, the
//! pane hides. ⌘W closes the active tab while the focus is in the pane (the `FileViewer` context)
//! and archives the thread outside it. The zoom hides the thread and keeps the splits.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    Action as _, App, Context, DragMoveEvent, Entity, EventEmitter, FocusHandle, Focusable,
    MouseButton, Subscription, WeakEntity, Window,
};
use ui::{ContextMenu, Divider, PopoverMenu, Tooltip, prelude::*, right_click_menu};

use crate::diff_tab::DiffTab;
use crate::file_document::FileDocument;
use crate::file_tab::{DisplayOptions, FileRef, FileTab, SizeLimits};
use crate::pane_layout::{Axis, Direction, Node};
use crate::style::{self, color};
use crate::subthread_tab::{SubthreadTab, SubthreadTabEvent};
use crate::thread_changes::ThreadChanges;
use crate::thread_view::{CheckoutFileOpened, ThreadView};
use crate::turn_files::TurnFiles;
use crate::window::TITLE_BAR_HEIGHT;
use crate::{
    ActivatePane, ActivatePaneDown, ActivatePaneLeft, ActivatePaneRight, ActivatePaneUp,
    CloseAllTabs, CloseFile, CloseOtherTabs, CloseTabsToTheLeft, CloseTabsToTheRight,
    SplitPaneDown, SplitPaneLeft, SplitPaneRight, SplitPaneUp, ToggleRightSidebar, ToggleZoom,
};
use trama_runtime::TurnFile;

/// The key context of the pane, as the reference's.
pub const FILE_VIEWER_CONTEXT: &str = "FileViewer";

/// The tab menu's entries, as the reference's.
pub const SPLIT_LEFT: &str = "Split Left";
pub const SPLIT_RIGHT: &str = "Split Right";
pub const SPLIT_UP: &str = "Split Up";
pub const SPLIT_DOWN: &str = "Split Down";
pub const CLOSE: &str = "Close";
pub const CLOSE_OTHERS: &str = "Close Others";
pub const CLOSE_LEFT: &str = "Close Left";
pub const CLOSE_RIGHT: &str = "Close Right";
pub const CLOSE_ALL: &str = "Close All";
/// The buttons right of the tabs, as the reference's.
pub const ZOOM_IN: &str = "Zoom In";
pub const ZOOM_OUT: &str = "Zoom Out";
pub const SPLIT_PANE: &str = "Split Pane";

/// The share of a leaf's shorter side that counts as its edge for a tab dropped there.
const DROP_EDGE: f32 = 0.25;

/// What the pane tells the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilePaneEvent {
    /// The last tab closed: the pane hides, and the focus goes back to the window.
    Emptied,
    /// The tabs, the active ones or the splits changed: what the thread keeps.
    Changed,
    OpenFile {
        file: FileRef,
        row: Option<u32>,
    },
    /// "Open as Primary" in a subthread's tab (#210): the thread opens as the main one.
    OpenAsPrimary(trama_core::ThreadId),
    /// "Back to Parent Thread" in a subthread's tab (#210).
    OpenParent(trama_core::ThreadId),
}

/// A leaf of the splits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct LeafId(u64);

impl LeafId {
    /// The number the leaf's selectors carry, as `file-pane-leaf-<id>`.
    pub const fn id(self) -> u64 {
        self.0
    }
}

/// What a tab of the pane shows: a file, as the reference's `OpenFile`, the thread's review
/// diff, as its `DiffItem` (#206), or a subthread, as its `SubagentTab` (#210).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaneItem {
    File(Entity<FileTab>),
    Diff(Entity<DiffTab>),
    Subthread(Entity<SubthreadTab>),
}

impl PaneItem {
    /// The file tab, when the item is one.
    pub const fn file(&self) -> Option<&Entity<FileTab>> {
        match self {
            Self::File(tab) => Some(tab),
            Self::Diff(_) | Self::Subthread(_) => None,
        }
    }

    /// The diff tab, when the item is one.
    pub const fn diff(&self) -> Option<&Entity<DiffTab>> {
        match self {
            Self::Diff(tab) => Some(tab),
            Self::File(_) | Self::Subthread(_) => None,
        }
    }

    /// The subthread's tab, when the item is one (#210).
    pub const fn subthread(&self) -> Option<&Entity<SubthreadTab>> {
        match self {
            Self::Subthread(tab) => Some(tab),
            Self::File(_) | Self::Diff(_) => None,
        }
    }

    pub fn entity_id(&self) -> gpui::EntityId {
        match self {
            Self::File(tab) => tab.entity_id(),
            Self::Diff(tab) => tab.entity_id(),
            Self::Subthread(tab) => tab.entity_id(),
        }
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match self {
            Self::File(tab) => tab.focus_handle(cx),
            Self::Diff(tab) => tab.focus_handle(cx),
            Self::Subthread(tab) => tab.read(cx).focus_handle(cx),
        }
    }

    /// The tab's title, and the selector's name: the file's path, "Changes", or the subthread's
    /// title, as `subthread-<id>`.
    fn title(&self, cx: &App) -> (SharedString, String) {
        match self {
            Self::File(tab) => {
                let tab = tab.read(cx);
                (tab.title().into(), tab.file().path.display().to_string())
            }
            Self::Diff(_) => (crate::diff_tab::CHANGES_TAB.into(), "changes".to_owned()),
            Self::Subthread(tab) => {
                let tab = tab.read(cx);
                (tab.title(), format!("subthread-{}", tab.thread()))
            }
        }
    }

    /// The thread's view whose comments the tab shows (#208).
    fn set_comment_view(&self, view: Option<WeakEntity<ThreadView>>, cx: &mut App) {
        match self {
            Self::File(tab) => tab.update(cx, |tab, cx| tab.set_comment_view(view, cx)),
            Self::Diff(tab) => tab.update(cx, |tab, cx| tab.set_comment_view(view, cx)),
            // The subthread's view has its own comments.
            Self::Subthread(_) => {}
        }
    }

    fn observe(&self, cx: &mut Context<FilePane>) -> Subscription {
        match self {
            Self::File(tab) => cx.observe(tab, |_, _, cx| cx.notify()),
            Self::Diff(tab) => cx.observe(tab, |_, _, cx| cx.notify()),
            Self::Subthread(tab) => {
                let view = tab.read(cx).view().clone();
                Subscription::join(
                    Subscription::join(
                        cx.observe(tab, |_, _, cx| cx.notify()),
                        cx.subscribe(tab, |_, _, event, cx| match *event {
                            SubthreadTabEvent::OpenAsPrimary(thread) => {
                                cx.emit(FilePaneEvent::OpenAsPrimary(thread));
                            }
                            SubthreadTabEvent::OpenParent(thread) => {
                                cx.emit(FilePaneEvent::OpenParent(thread));
                            }
                        }),
                    ),
                    // A link to a file in the subthread's transcript opens in this pane.
                    cx.subscribe(&view, |_, _, event: &CheckoutFileOpened, cx| {
                        cx.emit(FilePaneEvent::OpenFile {
                            file: event.file.clone(),
                            row: event.row,
                        });
                    }),
                )
            }
        }
    }

    fn into_any_element(self) -> AnyElement {
        match self {
            Self::File(tab) => tab.into_any_element(),
            Self::Diff(tab) => tab.into_any_element(),
            Self::Subthread(tab) => tab.into_any_element(),
        }
    }
}

/// A leaf: its tabs, in order, and the active one.
struct Leaf {
    tabs: Vec<PaneItem>,
    active: usize,
    observers: Vec<Subscription>,
    focus: FocusHandle,
}

impl Leaf {
    fn new(cx: &App) -> Self {
        Self {
            tabs: Vec::new(),
            active: 0,
            observers: Vec::new(),
            focus: cx.focus_handle(),
        }
    }

    fn active_item(&self) -> Option<&PaneItem> {
        self.tabs.get(self.active)
    }

    fn active_tab(&self) -> Option<&Entity<FileTab>> {
        self.active_item().and_then(PaneItem::file)
    }

    fn remove_tab(&mut self, index: usize) -> PaneItem {
        let tab = self.tabs.remove(index);
        drop(self.observers.remove(index));
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        tab
    }

    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.active_item()
            .map_or_else(|| self.focus.clone(), |tab| tab.focus_handle(cx))
    }
}

/// A tab being dragged: its leaf and its index there.
#[derive(Debug, Clone)]
pub struct DraggedTab {
    leaf: LeafId,
    index: usize,
    title: SharedString,
}

impl Render for DraggedTab {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_3()
            .py_1()
            .bg(color(style::CONTENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Label::new(self.title.clone()).size(LabelSize::Small))
    }
}

/// The handle between two children of a split, being dragged: the split's path in the tree and
/// the child before the handle.
#[derive(Debug, Clone)]
pub struct DraggedPaneSplit {
    path: Vec<usize>,
    index: usize,
}

impl Render for DraggedPaneSplit {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ColumnMode {
    Open,
    Folded,
    Zoomed,
}

/// The pane: its splits, the leaves' tabs, the active leaf and the zoom.
pub struct FilePane {
    layout: Node<LeafId>,
    leaves: HashMap<LeafId, Leaf>,
    active: LeafId,
    next_leaf: u64,
    mode: ColumnMode,
    /// The thread's width beside the pane, as the person dragged the divider; none for the
    /// automatic one. The thread keeps it (#201).
    thread_width: Option<f32>,
    resizing: bool,
    /// The kept tabs still opening after a restore, which close if they fail.
    restoring: HashSet<gpui::EntityId>,
    restore_timeout: Option<gpui::Task<()>>,
    /// Where a dragged tab would split the leaf under it, while it hovers an edge.
    drop_target: Option<(LeafId, Direction)>,
    /// The instance's settings file, with the display options' defaults.
    settings: PathBuf,
    workspace: Option<PathBuf>,
    /// Where the tabs read their files as they were before the thread's last turn (#205).
    turn_files: Option<TurnFiles>,
    /// Whether the title bar ends with the drawer's toggle, when the drawer is hidden.
    drawer_toggle: bool,
    /// The open thread's view, whose comments the tabs show and join (#208).
    comment_view: Option<(WeakEntity<ThreadView>, Subscription)>,
    focus: FocusHandle,
}

impl std::fmt::Debug for FilePane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FilePane")
            .field("layout", &self.layout)
            .field("active", &self.active)
            .field("mode", &self.mode)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<FilePaneEvent> for FilePane {}

#[path = "file_pane_restore.rs"]
mod restore;
pub use restore::RESTORE_TIMEOUT;

impl Focusable for FilePane {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.leaves
            .get(&self.active)
            .map_or_else(|| self.focus.clone(), |leaf| leaf.focus_handle(cx))
    }
}

impl FilePane {
    pub fn new(settings: PathBuf, workspace: Option<PathBuf>, cx: &mut Context<Self>) -> Self {
        let first = LeafId(0);
        Self {
            layout: Node::Leaf(first),
            leaves: HashMap::from([(first, Leaf::new(cx))]),
            active: first,
            next_leaf: 1,
            mode: ColumnMode::Open,
            thread_width: None,
            resizing: false,
            restoring: HashSet::new(),
            restore_timeout: None,
            drop_target: None,
            settings,
            workspace,
            turn_files: None,
            drawer_toggle: false,
            comment_view: None,
            focus: cx.focus_handle(),
        }
    }

    /// Where the tabs opened from now on read their files as they were before the thread's last
    /// turn.
    pub fn set_turn_files(&mut self, files: TurnFiles) {
        self.turn_files = Some(files);
    }

    /// The thread's view, whose comments the tabs show and join (#208): they follow its changes.
    pub fn set_comment_view(&mut self, view: &Entity<ThreadView>, cx: &mut Context<Self>) {
        let observer = cx.observe(view, |this, _, cx| this.sync_comment_view(cx));
        self.comment_view = Some((view.downgrade(), observer));
        self.sync_comment_view(cx);
    }

    fn sync_comment_view(&self, cx: &mut App) {
        let view = self.comment_view.as_ref().map(|(view, _)| view.clone());
        for item in self.leaves.values().flat_map(|leaf| &leaf.tabs) {
            item.set_comment_view(view.clone(), cx);
        }
    }

    /// Whether the pane has no tab, and so does not show.
    pub fn is_empty(&self) -> bool {
        self.leaves.values().all(|leaf| leaf.tabs.is_empty())
    }

    /// The leaves, left to right and top to bottom.
    pub fn leaves(&self) -> Vec<LeafId> {
        self.layout.leaves()
    }

    /// The splits.
    pub const fn layout(&self) -> &Node<LeafId> {
        &self.layout
    }

    /// The active leaf, where files open and the actions go.
    pub const fn active_leaf(&self) -> LeafId {
        self.active
    }

    /// Whether the pane fills the window, with the thread hidden.
    pub const fn is_zoomed(&self) -> bool {
        matches!(self.mode, ColumnMode::Zoomed)
    }

    pub(crate) const fn is_folded(&self) -> bool {
        matches!(self.mode, ColumnMode::Folded)
    }

    pub(crate) fn contains_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.contains_focused(window, cx)
    }

    pub(crate) const fn reveal(&mut self) {
        if self.is_folded() {
            self.mode = ColumnMode::Open;
        }
    }

    pub(crate) const fn fold(&mut self) {
        self.mode = ColumnMode::Folded;
    }

    /// The thread's width beside the pane, as the person dragged the divider; none for the
    /// automatic one.
    pub const fn thread_width(&self) -> Option<f32> {
        self.thread_width
    }

    /// Keeps the thread's width beside the pane, or the automatic one, and tells the window.
    pub(crate) fn set_thread_width(&mut self, width: Option<f32>, cx: &mut Context<Self>) {
        self.thread_width = width;
        cx.emit(FilePaneEvent::Changed);
        cx.notify();
    }

    /// The thread's width the thread kept, before its tabs open again.
    pub(crate) const fn restore_thread_width(&mut self, width: Option<f32>) {
        self.thread_width = width;
    }

    /// The index of the active tab of the active leaf.
    pub fn active_index(&self) -> Option<usize> {
        let leaf = self.leaves.get(&self.active)?;
        (!leaf.tabs.is_empty()).then_some(leaf.active)
    }

    /// The active tab of the active leaf, when it shows a file.
    pub fn active_tab(&self) -> Option<&Entity<FileTab>> {
        self.leaves.get(&self.active)?.active_tab()
    }

    /// The active tab of the active leaf.
    pub fn active_item(&self) -> Option<&PaneItem> {
        self.leaves.get(&self.active)?.active_item()
    }

    pub(crate) fn visible_diff(&self) -> Option<&Entity<DiffTab>> {
        self.leaves
            .values()
            .filter_map(Leaf::active_item)
            .find_map(PaneItem::diff)
    }

    /// The items of the leaf's tabs, in order.
    pub fn leaf_items(&self, leaf: LeafId) -> &[PaneItem] {
        self.leaves
            .get(&leaf)
            .map_or(&[], |leaf| leaf.tabs.as_slice())
    }

    /// The thread's diff tab, in any leaf, if one is open.
    pub fn diff_tab(&self) -> Option<&Entity<DiffTab>> {
        self.leaves
            .values()
            .flat_map(|leaf| &leaf.tabs)
            .find_map(PaneItem::diff)
    }

    fn file_tabs(&self) -> impl Iterator<Item = &Entity<FileTab>> {
        self.leaves
            .values()
            .flat_map(|leaf| &leaf.tabs)
            .filter_map(PaneItem::file)
    }

    /// The files of the active leaf's tabs, in order.
    pub fn files(&self, cx: &App) -> Vec<FileRef> {
        self.leaf_files(self.active, cx)
    }

    /// The files of the leaf's file tabs, in order.
    pub fn leaf_files(&self, leaf: LeafId, cx: &App) -> Vec<FileRef> {
        self.leaves.get(&leaf).map_or_else(Vec::new, |leaf| {
            leaf.tabs
                .iter()
                .filter_map(PaneItem::file)
                .map(|tab| tab.read(cx).file().clone())
                .collect()
        })
    }

    /// The active tab of the leaf.
    pub fn leaf_active_tab(&self, leaf: LeafId) -> Option<&Entity<FileTab>> {
        self.leaves.get(&leaf)?.active_tab()
    }

    /// The tabs of the files at `path` or inside it, in the checkout at `root`, in every leaf.
    fn tabs_under(&self, root: &Path, path: &Path, cx: &App) -> Vec<Entity<FileTab>> {
        self.file_tabs()
            .filter(|tab| {
                let file = tab.read(cx).file();
                file.path.starts_with(path)
                    && file
                        .root()
                        .is_some_and(|tab_root| crate::project_panel::same_folder(tab_root, root))
            })
            .cloned()
            .collect()
    }

    /// The entry at `from` was renamed to `to` in the Project panel (#203): its tabs follow it,
    /// with the new name, and the pane keeps them.
    pub fn entry_renamed(
        &mut self,
        root: &Path,
        from: &Path,
        to: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let tabs = self.tabs_under(root, from, cx);
        if tabs.is_empty() {
            return;
        }
        for tab in tabs {
            tab.update(cx, |tab, cx| {
                let moved = tab
                    .file()
                    .path
                    .strip_prefix(from)
                    .map_or_else(|_| to.to_path_buf(), |rest| to.join(rest));
                tab.move_to(moved, window, cx);
            });
        }
        cx.emit(FilePaneEvent::Changed);
        cx.notify();
    }

    /// The entry at `path` was deleted in the Project panel (#203): its tabs stay with the last
    /// contents, as a file deleted on the disk (L160).
    pub fn entry_deleted(&self, root: &Path, path: &Path, cx: &mut App) {
        for tab in self.tabs_under(root, path, cx) {
            tab.update(cx, |tab, cx| tab.recheck(cx));
        }
    }

    pub(crate) const fn set_drawer_toggle(&mut self, shown: bool) {
        self.drawer_toggle = shown;
    }

    /// Opens the file in a new tab of the active leaf, or activates the tab there that has it,
    /// and goes to the row, counted from zero. The tab takes the focus.
    pub fn open(
        &mut self,
        file: FileRef,
        row: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_tab(file, row, true, window, cx);
    }

    pub(crate) fn open_tab(
        &mut self,
        file: FileRef,
        row: Option<u32>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaf = self.active;
        if let Some(index) = self.index_of(leaf, &file, cx) {
            if let Some(row) = row
                && let Some(tab) = self.leaves[&leaf].tabs[index].file()
            {
                tab.update(cx, |tab, cx| tab.go_to_row(row, window, cx));
            }
            self.activate_tab(leaf, index, focus.then_some(window), cx);
            return;
        }
        let tab = self.new_tab(file, row, window, cx);
        self.push(leaf, PaneItem::File(tab), focus.then_some(window), cx);
    }

    fn new_tab(
        &self,
        file: FileRef,
        row: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileTab> {
        let options = DisplayOptions::load(&self.settings);
        let limits = SizeLimits::load(&self.settings);
        let (pane, files) = (cx.entity().downgrade(), self.turn_files.clone());
        cx.new(|cx| {
            let mut tab = FileTab::new(
                file,
                row,
                options,
                limits,
                self.workspace.clone(),
                window,
                cx,
            );
            tab.connect(pane, files, cx);
            tab
        })
    }

    /// "Review Changes": activates the thread's diff tab, in whichever leaf has it, or opens it in
    /// the active leaf, as the reference's `DiffItem` (#206). The tab takes the focus when asked.
    pub fn open_diff(
        &mut self,
        changes: &Entity<ThreadChanges>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffTab> {
        let found = self.leaves.iter().find_map(|(leaf, entry)| {
            entry
                .tabs
                .iter()
                .position(|item| item.diff().is_some())
                .map(|index| (*leaf, index))
        });
        if let Some((leaf, index)) = found {
            self.activate_tab(leaf, index, focus.then_some(window), cx);
            if let Some(diff) = self.leaves[&leaf].tabs[index].diff() {
                return diff.clone();
            }
        }
        let diff = Self::new_diff_tab(changes.clone(), window, cx);
        self.push(
            self.active,
            PaneItem::Diff(diff.clone()),
            focus.then_some(window),
            cx,
        );
        diff
    }

    fn new_diff_tab(
        changes: Entity<ThreadChanges>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<DiffTab> {
        let pane = cx.entity().downgrade();
        cx.new(|cx| DiffTab::new(changes, pane, window, cx))
    }

    /// Activates the subthread's tab, in whichever leaf has it, or opens the tab `make` builds in
    /// the active leaf, as the reference's `SubagentTab` (#210). The tab takes the focus.
    pub fn open_subthread(
        &mut self,
        thread: trama_core::ThreadId,
        make: impl FnOnce(&mut Window, &mut Context<Self>) -> Entity<SubthreadTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<SubthreadTab> {
        if let Some((leaf, index)) = self.subthread_place(thread, cx) {
            self.activate_tab(leaf, index, Some(window), cx);
            if let Some(tab) = self.leaves[&leaf].tabs[index].subthread() {
                return tab.clone();
            }
        }
        let tab = make(window, cx);
        self.push(
            self.active,
            PaneItem::Subthread(tab.clone()),
            Some(window),
            cx,
        );
        tab
    }

    /// The subthreads' tabs, in any leaf.
    pub fn subthread_tabs(&self) -> impl Iterator<Item = &Entity<SubthreadTab>> {
        self.leaves
            .values()
            .flat_map(|leaf| &leaf.tabs)
            .filter_map(PaneItem::subthread)
    }

    fn subthread_place(&self, thread: trama_core::ThreadId, cx: &App) -> Option<(LeafId, usize)> {
        self.leaves.iter().find_map(|(leaf, entry)| {
            let index = entry.tabs.iter().position(|item| {
                item.subthread()
                    .is_some_and(|tab| tab.read(cx).thread() == thread)
            })?;
            Some((*leaf, index))
        })
    }

    /// Closes the subthread's tabs, as "Open as Primary" does (#210).
    pub fn close_subthread(
        &mut self,
        thread: trama_core::ThreadId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        while let Some((leaf, index)) = self.subthread_place(thread, cx) {
            self.close_in(leaf, index, window, cx);
        }
    }

    /// The tab of the leaf that has the latest file.
    fn index_of(&self, leaf: LeafId, file: &FileRef, cx: &App) -> Option<usize> {
        self.leaves.get(&leaf)?.tabs.iter().position(|tab| {
            tab.file().is_some_and(|tab| {
                let tab = tab.read(cx);
                tab.file() == file && !tab.is_recorded()
            })
        })
    }

    /// Opens the file as a turn recorded it (#205) in a new tab of the active leaf, read only, or
    /// activates the tab there that has that version. The tab takes the focus.
    pub fn open_recorded(
        &mut self,
        file: FileRef,
        recorded: &TurnFile,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let leaf = self.active;
        let found = self.leaves.get(&leaf).and_then(|entry| {
            entry.tabs.iter().position(|tab| {
                tab.file().is_some_and(|tab| {
                    let tab = tab.read(cx);
                    tab.file() == &file
                        && tab
                            .shown_revision()
                            .is_some_and(|shown| shown.state == recorded.state)
                })
            })
        });
        if let Some(index) = found {
            self.activate_tab(leaf, index, Some(window), cx);
            return;
        }
        let tab = self.new_recorded_tab(file, Arc::new(recorded.clone()), window, cx);
        self.push(leaf, PaneItem::File(tab), Some(window), cx);
    }

    fn new_recorded_tab(
        &self,
        file: FileRef,
        recorded: Arc<TurnFile>,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Entity<FileTab> {
        let options = DisplayOptions::load(&self.settings);
        let (pane, files) = (cx.entity().downgrade(), self.turn_files.clone());
        cx.new(|cx| {
            let mut tab = FileTab::recorded_tab(file, recorded, options, window, cx);
            tab.connect(pane, files, cx);
            tab
        })
    }

    /// Reads again each tab's file as it was before the thread's last turn, as after a turn ended.
    pub fn refresh_recorded(&self, cx: &mut Context<Self>) {
        for tab in self.file_tabs() {
            tab.update(cx, FileTab::refresh_recorded);
        }
    }

    fn push(
        &mut self,
        leaf: LeafId,
        tab: PaneItem,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let observer = tab.observe(cx);
        tab.set_comment_view(self.comment_view.as_ref().map(|(view, _)| view.clone()), cx);
        let Some(entry) = self.leaves.get_mut(&leaf) else {
            return;
        };
        entry.observers.push(observer);
        entry.tabs.push(tab);
        let index = entry.tabs.len() - 1;
        self.activate_tab(leaf, index, window, cx);
    }

    /// Activates the tab of the active leaf, with the focus in it. The Project panel's selection
    /// does not follow (L153): only opening a file moves it.
    pub fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.activate_in(self.active, index, window, cx);
    }

    /// Activates the leaf and its tab, with the focus in it.
    pub fn activate_in(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.activate_tab(leaf, index, Some(window), cx);
    }

    fn activate_tab(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: Option<&mut Window>,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.leaves.get_mut(&leaf) else {
            return;
        };
        let Some(tab) = entry.tabs.get(index) else {
            return;
        };
        if let Some(window) = window {
            window.focus(&tab.focus_handle(cx), cx);
        }
        entry.active = index;
        self.active = leaf;
        cx.emit(FilePaneEvent::Changed);
        cx.notify();
    }

    /// Makes the leaf the active one, as a click in it does, without moving the focus.
    fn select_leaf(&mut self, leaf: LeafId, cx: &mut Context<Self>) {
        if self.active != leaf && self.leaves.contains_key(&leaf) {
            self.active = leaf;
            cx.emit(FilePaneEvent::Changed);
            cx.notify();
        }
    }

    /// "Close": closes the tab of the active leaf; the one to its right becomes active, or the
    /// one to its left.
    pub fn close(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_in(self.active, index, window, cx);
    }

    /// "Close Others": keeps only the tab, in the active leaf.
    pub fn close_others(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_others_in(self.active, index, window, cx);
    }

    /// "Close Left": closes the tabs left of the tab, in the active leaf.
    pub fn close_left(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_left_in(self.active, index, window, cx);
    }

    /// "Close Right": closes the tabs right of the tab, in the active leaf.
    pub fn close_right(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.close_right_in(self.active, index, window, cx);
    }

    /// "Close All": closes the active leaf's tabs.
    pub fn close_all(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.close_all_in(self.active, window, cx);
    }

    fn close_in(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_tabs(leaf, index, window, cx, |entry| {
            drop(entry.remove_tab(index));
        });
    }

    fn close_focused(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entry = self
            .leaves
            .values()
            .find(|entry| entry.focus.contains_focused(window, cx))
            .or_else(|| self.leaves.get(&self.active));
        match entry.and_then(Leaf::active_item).cloned() {
            Some(PaneItem::File(tab)) => self.close_after_save(tab, window, cx),
            Some(item) => self.close_item(&item, window, cx),
            None => {}
        }
    }

    fn place_of(&self, item: &PaneItem) -> Option<(LeafId, usize)> {
        self.leaves.iter().find_map(|(leaf, entry)| {
            let index = entry.tabs.iter().position(|open| open == item)?;
            Some((*leaf, index))
        })
    }

    fn close_item(&mut self, item: &PaneItem, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((leaf, index)) = self.place_of(item) {
            self.close_in(leaf, index, window, cx);
        }
    }

    fn close_after_save(
        &mut self,
        tab: Entity<FileTab>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((leaf, index)) = self.place_of(&PaneItem::File(tab.clone())) else {
            return;
        };
        let Some(document) = tab.read(cx).document().cloned() else {
            self.close_in(leaf, index, window, cx);
            return;
        };
        if let Some(idle) = document.update(cx, FileDocument::prepare_close) {
            cx.spawn_in(window, async move |pane, cx| {
                if idle.await.is_ok() {
                    pane.update_in(cx, |pane, window, cx| {
                        pane.close_after_save(tab, window, cx);
                    })
                    .ok();
                }
            })
            .detach();
        } else if document.read(cx).can_close(cx) {
            self.close_in(leaf, index, window, cx);
        }
    }

    fn close_others_in(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_tabs(leaf, index, window, cx, |entry| {
            entry.tabs = vec![entry.tabs.remove(index)];
            entry.observers = vec![entry.observers.remove(index)];
            entry.active = 0;
        });
    }

    fn close_left_in(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_tabs(leaf, index, window, cx, |entry| {
            entry.tabs.drain(..index);
            entry.observers.drain(..index);
            entry.active = entry.active.saturating_sub(index);
        });
    }

    fn close_right_in(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.edit_tabs(leaf, index, window, cx, |entry| {
            entry.tabs.truncate(index + 1);
            entry.observers.truncate(index + 1);
            entry.active = entry.active.min(index);
        });
    }

    fn close_all_in(&mut self, leaf: LeafId, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_tabs(leaf, 0, window, cx, |entry| {
            entry.tabs.clear();
            entry.observers.clear();
            entry.active = 0;
        });
    }

    /// Changes the leaf's tabs, when it has the tab at the index (or is empty, for "Close All"),
    /// and then closes the leaf if it has no tab left.
    fn edit_tabs(
        &mut self,
        leaf: LeafId,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
        edit: impl FnOnce(&mut Leaf),
    ) {
        let focused = self.focus.contains_focused(window, cx);
        let Some(entry) = self.leaves.get_mut(&leaf) else {
            return;
        };
        if index >= entry.tabs.len() && index > 0 {
            return;
        }
        edit(entry);
        if entry.tabs.is_empty() {
            self.remove_leaf(leaf);
        }
        self.closed(focused, window, cx);
    }

    /// Takes the empty leaf out of the splits, unless it is the last one; the active leaf moves
    /// to the first one when it was this.
    fn remove_leaf(&mut self, leaf: LeafId) {
        if let Some(next) = self.layout.remove(leaf) {
            self.leaves.remove(&leaf);
            if self.active == leaf {
                self.active = next;
            }
        }
    }

    fn closed(&mut self, focused: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_empty() {
            self.mode = ColumnMode::Open;
            cx.emit(FilePaneEvent::Emptied);
        } else if focused {
            let focus = self.focus_handle(cx);
            window.focus(&focus, cx);
        }
        cx.emit(FilePaneEvent::Changed);
        cx.notify();
    }

    fn with_active(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        close: fn(&mut Self, LeafId, usize, &mut Window, &mut Context<Self>),
    ) {
        if let Some(index) = self.active_index() {
            close(self, self.active, index, window, cx);
        }
    }

    /// "Split Left/Right/Up/Down": opens the active leaf's tab in a new leaf on that side, which
    /// becomes the active one.
    pub fn split(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.active_index() {
            self.split_tab(self.active, index, direction, window, cx);
        }
    }

    /// Opens the leaf's tab in a new leaf on that side of it, which becomes the active one.
    pub fn split_tab(
        &mut self,
        leaf: LeafId,
        index: usize,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(tab) = self
            .leaves
            .get(&leaf)
            .and_then(|entry| entry.tabs.get(index))
        else {
            return;
        };
        let tab = match tab {
            PaneItem::File(tab) => tab.clone(),
            PaneItem::Subthread(tab) => {
                // The copy is another view of the same thread, as a file's is of the same file.
                let (thread, title, store) = {
                    let tab = tab.read(cx);
                    let store = tab.view().read(cx).store().clone();
                    (tab.thread(), tab.title(), store)
                };
                let new = self.add_leaf(leaf, direction, cx);
                let settings = self.settings.clone();
                let view = cx.new(|cx| ThreadView::new(store, settings, window, cx));
                let tab = cx.new(|cx| SubthreadTab::new(thread, view, title, cx));
                self.push(new, PaneItem::Subthread(tab), Some(window), cx);
                return;
            }
            PaneItem::Diff(diff) => {
                let changes = diff.read(cx).changes().clone();
                let new = self.add_leaf(leaf, direction, cx);
                let diff = Self::new_diff_tab(changes, window, cx);
                self.push(new, PaneItem::Diff(diff), Some(window), cx);
                return;
            }
        };
        let (file, row, shown) = {
            let tab = tab.read(cx);
            // A Markdown file in its preview opens in its preview, without a row to go to.
            let row = (!tab.shows_preview()).then(|| tab.caret_row(cx)).flatten();
            (tab.file().clone(), row, tab.shown_file())
        };
        let new = self.add_leaf(leaf, direction, cx);
        let tab = match shown {
            Some(shown) => self.new_recorded_tab(file, shown, window, cx),
            None => self.new_tab(file, row, window, cx),
        };
        self.push(new, PaneItem::File(tab), Some(window), cx);
    }

    fn add_leaf(&mut self, beside: LeafId, direction: Direction, cx: &App) -> LeafId {
        let new = LeafId(self.next_leaf);
        self.next_leaf += 1;
        self.leaves.insert(new, Leaf::new(cx));
        self.layout.split(beside, new, direction);
        new
    }

    /// Moves the tab to a new leaf on that side of the leaf it is dropped on; the leaf it left
    /// closes when it has no tab left.
    fn drop_tab(
        &mut self,
        dragged: &DraggedTab,
        target: LeafId,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(source) = self.leaves.get_mut(&dragged.leaf) else {
            return;
        };
        if dragged.index >= source.tabs.len() || dragged.leaf == target && source.tabs.len() == 1 {
            return;
        }
        let tab = source.remove_tab(dragged.index);
        if source.tabs.is_empty() {
            self.remove_leaf(dragged.leaf);
        }
        let new = self.add_leaf(target, direction, cx);
        self.push(new, tab, Some(window), cx);
    }

    /// "Activate Pane" by index, as the reference's: the leaf at the index, left to right and top
    /// to bottom, takes the focus; without one, the active tab splits to the right.
    pub fn activate_pane_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        match self.layout.leaves().get(index).copied() {
            Some(leaf) => {
                let tab = self.leaves.get(&leaf).map_or(0, |entry| entry.active);
                self.activate_in(leaf, tab, window, cx);
            }
            None => self.split(Direction::Right, window, cx),
        }
    }

    /// Moves the leaf's tab to another place among its tabs, as the reference's `move_tab`; the
    /// active tab stays the active one.
    pub fn move_tab(
        &mut self,
        leaf: LeafId,
        from: usize,
        to: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(entry) = self.leaves.get_mut(&leaf) else {
            return;
        };
        if from == to || from >= entry.tabs.len() || to >= entry.tabs.len() {
            return;
        }
        let active = entry.tabs[entry.active].clone();
        let tab = entry.tabs.remove(from);
        let observer = entry.observers.remove(from);
        entry.tabs.insert(to, tab);
        entry.observers.insert(to, observer);
        let index = entry
            .tabs
            .iter()
            .position(|tab| *tab == active)
            .unwrap_or(to);
        self.activate_in(leaf, index, window, cx);
    }

    /// "Activate Pane Left/Right/Up/Down": moves the focus to the leaf next to the active one.
    pub fn activate_pane(
        &mut self,
        direction: Direction,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(leaf) = self.layout.neighbor(self.active, direction)
            && let Some(index) = self.leaves.get(&leaf).map(|entry| entry.active)
        {
            self.activate_in(leaf, index, window, cx);
        }
    }

    /// "Zoom In" / "Zoom Out": the pane fills the window, with the thread hidden, or goes back.
    pub fn toggle_zoom(&mut self, cx: &mut Context<Self>) {
        if self.is_empty() {
            return;
        }
        // As the reference's `handle_toggle_zoom`, the zoom is not kept.
        self.mode = if self.is_zoomed() {
            ColumnMode::Open
        } else {
            ColumnMode::Zoomed
        };
        cx.notify();
    }

    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.resizing) {
            cx.emit(FilePaneEvent::Changed);
        }
    }

    fn render_tab(&self, leaf: LeafId, index: usize, cx: &Context<Self>) -> impl IntoElement {
        let entry = &self.leaves[&leaf];
        let item = &entry.tabs[index];
        let (title, path) = item.title(cx);
        let deleted = item.file().is_some_and(|tab| tab.read(cx).deleted(cx));
        let active = index == entry.active;
        let focused = active && leaf == self.active;
        let pane = cx.entity().downgrade();
        let selector = format!("file-tab-{path}");
        let group = SharedString::from(format!("file-tab-{}-{index}", leaf.0));
        let dragged = DraggedTab {
            leaf,
            index,
            title: title.clone(),
        };
        right_click_menu(SharedString::from(format!(
            "file-tab-context-menu-{}-{index}",
            leaf.0
        )))
        .trigger({
            let pane = pane.clone();
            move |_, _, _| {
                let close_pane = pane.clone();
                let close_selector = format!("close-tab-{path}");
                h_flex()
                    .id(SharedString::from(format!("file-tab-{}-{index}", leaf.0)))
                    .debug_selector(move || selector)
                    .group(group.clone())
                    .h_full()
                    .pl_3()
                    .pr_1()
                    .gap_1()
                    .flex_none()
                    .cursor_pointer()
                    .border_r_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .bg(color(if active {
                        style::CONTENT_BACKGROUND
                    } else {
                        style::TITLE_BAR_BACKGROUND
                    }))
                    .child(Label::new(title).size(LabelSize::Small).color(if active {
                        Color::Default
                    } else {
                        Color::Muted
                    }))
                    .when(focused, |this| {
                        this.child(div().debug_selector({
                            let path = path.clone();
                            move || format!("file-tab-{path}-active")
                        }))
                    })
                    .when(deleted, |this| {
                        let path = SharedString::from(path.clone());
                        this.tooltip(Tooltip::element(move |_, _| deleted_tooltip(path.clone())))
                    })
                    .child(
                        div()
                            .debug_selector(move || close_selector)
                            .invisible()
                            .group_hover(group, Styled::visible)
                            .child(
                                IconButton::new(("close-tab", index), IconName::Close)
                                    .icon_size(IconSize::XSmall)
                                    .icon_color(Color::Muted)
                                    .on_click(move |_, window, cx| {
                                        cx.stop_propagation();
                                        close_pane
                                            .update(cx, |pane, cx| {
                                                pane.close_in(leaf, index, window, cx);
                                            })
                                            .ok();
                                    }),
                            ),
                    )
                    .on_drag(dragged.clone(), |dragged, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| dragged.clone())
                    })
                    .on_drop({
                        let pane = pane.clone();
                        move |dragged: &DraggedTab, window, cx| {
                            if dragged.leaf == leaf {
                                cx.stop_propagation();
                                pane.update(cx, |pane, cx| {
                                    pane.move_tab(leaf, dragged.index, index, window, cx);
                                })
                                .ok();
                            }
                        }
                    })
                    .on_click(move |_, window, cx| {
                        pane.update(cx, |pane, cx| pane.activate_in(leaf, index, window, cx))
                            .ok();
                    })
            }
        })
        .menu(move |window, cx| tab_context_menu(pane.clone(), leaf, index, window, cx))
    }

    fn render_title_bar(
        &self,
        leaf: LeafId,
        top_right: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let count = self.leaves[&leaf].tabs.len();
        let tabs = (0..count)
            .map(|index| self.render_tab(leaf, index, cx).into_any_element())
            .collect::<Vec<_>>();
        let pane = cx.entity().downgrade();
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .id(("file-tabs", leaf.0))
                    .debug_selector(|| "file-tabs".to_owned())
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .overflow_x_scroll()
                    .children(tabs),
            )
            .child(
                h_flex()
                    .h_full()
                    .flex_none()
                    .px_2()
                    .gap_1()
                    .border_l_1()
                    .border_color(color(style::BORDER_VARIANT))
                    // As the reference, the zoom shows once, at the top right.
                    .when(top_right, |this| this.child(self.zoom_button(cx)))
                    .child(
                        div()
                            .debug_selector(move || format!("split-pane-menu-{}", leaf.0))
                            .child(
                                PopoverMenu::new(("split-pane-menu", leaf.0))
                                    .anchor(gpui::Anchor::TopRight)
                                    .attach(gpui::Anchor::BottomRight)
                                    .menu(move |window, cx| {
                                        Some(split_pane_menu(pane.clone(), leaf, window, cx))
                                    })
                                    .trigger_with_tooltip(
                                        IconButton::new(
                                            ("split-pane-menu", leaf.0),
                                            IconName::Split,
                                        )
                                        .icon_size(IconSize::Small)
                                        .icon_color(Color::Muted),
                                        Tooltip::text(SPLIT_PANE),
                                    ),
                            ),
                    )
                    .when(top_right && self.drawer_toggle, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "toggle-right-sidebar".to_owned())
                                .child(
                                    IconButton::new(
                                        "toggle-right-sidebar",
                                        IconName::ThreadsSidebarRightClosed,
                                    )
                                    .icon_size(IconSize::Small)
                                    .icon_color(Color::Muted)
                                    .tooltip(Tooltip::text("Toggle Right Sidebar"))
                                    .on_click(
                                        |_, window, cx| {
                                            window.dispatch_action(
                                                ToggleRightSidebar.boxed_clone(),
                                                cx,
                                            );
                                        },
                                    ),
                                ),
                        )
                    }),
            )
    }

    /// "Zoom In", or "Zoom Out" while zoomed.
    fn zoom_button(&self, cx: &Context<Self>) -> impl IntoElement {
        let (icon, tooltip) = if self.is_zoomed() {
            (IconName::Minimize, ZOOM_OUT)
        } else {
            (IconName::Maximize, ZOOM_IN)
        };
        div().debug_selector(|| "file-zoom".to_owned()).child(
            IconButton::new("file-zoom", icon)
                .icon_size(IconSize::Small)
                .icon_color(Color::Muted)
                .tooltip(Tooltip::text(tooltip))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_zoom(cx))),
        )
    }

    fn render_leaf(&self, leaf: LeafId, top_right: bool, cx: &Context<Self>) -> AnyElement {
        let entry = &self.leaves[&leaf];
        let drop_target = self
            .drop_target
            .filter(|(target, _)| *target == leaf)
            .map(|(_, direction)| direction);
        v_flex()
            .id(("file-pane-leaf", leaf.0))
            .debug_selector(move || format!("file-pane-leaf-{}", leaf.0))
            .flex_1()
            .min_h_0()
            .min_w_0()
            .w_full()
            .track_focus(&entry.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.select_leaf(leaf, cx)),
            )
            .child(self.render_title_bar(leaf, top_right, cx))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .children(entry.active_item().cloned().map(PaneItem::into_any_element))
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedTab>, _, cx| {
                            let direction = drop_direction(event);
                            let target = direction.map(|direction| (leaf, direction));
                            if this.drop_target.filter(|(at, _)| *at == leaf) != target
                                && (target.is_some()
                                    || this.drop_target.is_some_and(|(at, _)| at == leaf))
                            {
                                this.drop_target = target;
                                cx.notify();
                            }
                        },
                    ))
                    .on_drop(cx.listener(move |this, dragged: &DraggedTab, window, cx| {
                        let target = this.drop_target.take();
                        if let Some((at, direction)) = target
                            && at == leaf
                        {
                            this.drop_tab(dragged, leaf, direction, window, cx);
                        }
                        cx.notify();
                    }))
                    .children(drop_target.map(|direction| {
                        drop_overlay(leaf, direction, cx.theme().colors().drop_target_background)
                    })),
            )
            .into_any_element()
    }

    fn render_node(
        &self,
        node: &Node<LeafId>,
        path: &mut Vec<usize>,
        top_right: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        match node {
            Node::Leaf(leaf) => self.render_leaf(*leaf, top_right, cx),
            Node::Split { axis, children } => {
                let axis = *axis;
                let total = children.iter().map(|(_, share)| share).sum::<f32>();
                let last = children.len() - 1;
                let mut elements = Vec::with_capacity(children.len() * 2);
                for (index, (child, share)) in children.iter().enumerate() {
                    path.push(index);
                    let child_top_right = top_right
                        && (axis == Axis::Vertical && index == 0
                            || axis == Axis::Horizontal && index == last);
                    let element = self.render_node(child, path, child_top_right, cx);
                    path.pop();
                    elements.push(
                        // A column, so the child fills it whatever the split's axis.
                        v_flex()
                            .flex_basis(px(0.))
                            .flex_grow(*share / total)
                            .flex_shrink_0()
                            .min_w_0()
                            .min_h_0()
                            .overflow_hidden()
                            .child(element)
                            .into_any_element(),
                    );
                    if index < last {
                        elements.push(split_handle(axis, path.clone(), index).into_any_element());
                    }
                }
                let split_path = path.clone();
                // Not `h_flex`, which centers its children instead of stretching them.
                let container = match axis {
                    Axis::Horizontal => div().flex().flex_row(),
                    Axis::Vertical => div().flex().flex_col(),
                };
                container
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .on_drag_move(cx.listener(
                        move |this, event: &DragMoveEvent<DraggedPaneSplit>, _, cx| {
                            let dragged = event.drag(cx);
                            if dragged.path != split_path {
                                return;
                            }
                            let (index, bounds) = (dragged.index, event.bounds);
                            let (offset, length) = match axis {
                                Axis::Horizontal => {
                                    (event.event.position.x - bounds.left(), bounds.size.width)
                                }
                                Axis::Vertical => {
                                    (event.event.position.y - bounds.top(), bounds.size.height)
                                }
                            };
                            let length = f32::from(length);
                            let at = f32::from(offset) / length;
                            this.layout.resize(&split_path, index, at, length);
                            this.resizing = true;
                            cx.notify();
                        },
                    ))
                    .children(elements)
                    .into_any_element()
            }
        }
    }
}

/// The handle between two children of a split, which resizes them.
fn split_handle(axis: Axis, path: Vec<usize>, index: usize) -> impl IntoElement {
    let mut id = String::from("file-pane-split-handle-");
    for step in &path {
        let _ = write!(id, "{step}-");
    }
    let _ = write!(id, "{index}");
    let selector = id.clone();
    div()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .flex_none()
        .bg(color(style::BORDER_VARIANT))
        .map(|this| match axis {
            Axis::Horizontal => this.w(px(1.)).h_full().cursor_col_resize(),
            Axis::Vertical => this.h(px(1.)).w_full().cursor_row_resize(),
        })
        .child(div().absolute().map(|this| match axis {
            Axis::Horizontal => this.w(px(6.)).h_full().left(px(-3.)),
            Axis::Vertical => this.h(px(6.)).w_full().top(px(-3.)),
        }))
        .relative()
        .on_drag(DraggedPaneSplit { path, index }, |dragged, _, _, cx| {
            cx.stop_propagation();
            cx.new(|_| dragged.clone())
        })
}

/// The side of a leaf a dragged tab would split it at: an edge, within `DROP_EDGE` of the leaf's
/// shorter side.
fn drop_direction(event: &DragMoveEvent<DraggedTab>) -> Option<Direction> {
    let bounds = event.bounds;
    if !bounds.contains(&event.event.position) {
        return None;
    }
    let edge = bounds.size.width.min(bounds.size.height) * DROP_EDGE;
    let x = event.event.position.x - bounds.left();
    let y = event.event.position.y - bounds.top();
    let distances = [
        (x, Direction::Left),
        (bounds.size.width - x, Direction::Right),
        (y, Direction::Up),
        (bounds.size.height - y, Direction::Down),
    ];
    distances
        .into_iter()
        .filter(|(distance, _)| *distance < edge)
        .min_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)))
        .map(|(_, direction)| direction)
}

/// The half of the leaf a dropped tab would take.
fn drop_overlay(leaf: LeafId, direction: Direction, background: gpui::Hsla) -> impl IntoElement {
    div()
        .debug_selector(move || format!("file-pane-drop-{}", leaf.0))
        .absolute()
        .bg(background)
        .map(|this| match direction {
            Direction::Left => this.top_0().left_0().h_full().w_1_2(),
            Direction::Right => this.top_0().right_0().h_full().w_1_2(),
            Direction::Up => this.top_0().left_0().w_full().h_1_2(),
            Direction::Down => this.bottom_0().left_0().w_full().h_1_2(),
        })
}

/// The four splits, each with its action.
fn split_entries(
    menu: ContextMenu,
    pane: &WeakEntity<FilePane>,
    leaf: LeafId,
    index: Option<usize>,
) -> ContextMenu {
    let entry = |label: &'static str, action: Box<dyn gpui::Action>, direction: Direction| {
        let pane = pane.clone();
        ui::ContextMenuEntry::new(label)
            .action(action)
            .handler(move |window, cx| {
                pane.update(cx, |pane, cx| {
                    let index = index.or_else(|| pane.leaves.get(&leaf).map(|entry| entry.active));
                    if let Some(index) = index {
                        pane.split_tab(leaf, index, direction, window, cx);
                    }
                })
                .ok();
            })
    };
    menu.item(entry(SPLIT_LEFT, Box::new(SplitPaneLeft), Direction::Left))
        .item(entry(
            SPLIT_RIGHT,
            Box::new(SplitPaneRight),
            Direction::Right,
        ))
        .item(entry(SPLIT_UP, Box::new(SplitPaneUp), Direction::Up))
        .item(entry(SPLIT_DOWN, Box::new(SplitPaneDown), Direction::Down))
}

/// The "Split Pane" button's menu, as the reference's `build_split_pane_menu`: the leaf's active
/// tab opens in the new split.
pub fn split_pane_menu(
    pane: WeakEntity<FilePane>,
    leaf: LeafId,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, move |menu, _, _| {
        split_entries(menu, &pane, leaf, None)
    })
}

/// The tab's menu, as the reference's `build_tab_context_menu`.
pub fn tab_context_menu(
    pane: WeakEntity<FilePane>,
    leaf: LeafId,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, move |menu, _, _| {
        let entry = |label: &'static str,
                     action: Box<dyn gpui::Action>,
                     close: fn(
            &mut FilePane,
            LeafId,
            usize,
            &mut Window,
            &mut Context<FilePane>,
        )| {
            let pane = pane.clone();
            ui::ContextMenuEntry::new(label)
                .action(action)
                .handler(move |window, cx| {
                    pane.update(cx, |pane, cx| close(pane, leaf, index, window, cx))
                        .ok();
                })
        };
        let close_all = pane.clone();
        split_entries(menu, &pane, leaf, Some(index))
            .separator()
            .item(entry(CLOSE, Box::new(CloseFile), FilePane::close_in))
            .item(entry(
                CLOSE_OTHERS,
                Box::new(CloseOtherTabs),
                FilePane::close_others_in,
            ))
            .item(entry(
                CLOSE_LEFT,
                Box::new(CloseTabsToTheLeft),
                FilePane::close_left_in,
            ))
            .item(entry(
                CLOSE_RIGHT,
                Box::new(CloseTabsToTheRight),
                FilePane::close_right_in,
            ))
            .separator()
            .item(
                ui::ContextMenuEntry::new(CLOSE_ALL)
                    .action(Box::new(CloseAllTabs))
                    .handler(move |window, cx| {
                        close_all
                            .update(cx, |pane, cx| pane.close_all_in(leaf, window, cx))
                            .ok();
                    }),
            )
    })
}

impl FilePane {
    fn on_actions(div: gpui::Stateful<gpui::Div>, cx: &Context<Self>) -> gpui::Stateful<gpui::Div> {
        div.on_action(cx.listener(|this, _: &CloseFile, window, cx| {
            this.close_focused(window, cx);
        }))
        .on_action(cx.listener(|this, _: &CloseOtherTabs, window, cx| {
            this.with_active(window, cx, Self::close_others_in);
        }))
        .on_action(cx.listener(|this, _: &CloseTabsToTheLeft, window, cx| {
            this.with_active(window, cx, Self::close_left_in);
        }))
        .on_action(cx.listener(|this, _: &CloseTabsToTheRight, window, cx| {
            this.with_active(window, cx, Self::close_right_in);
        }))
        .on_action(cx.listener(|this, _: &CloseAllTabs, window, cx| {
            this.close_all(window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitPaneLeft, window, cx| {
            this.split(Direction::Left, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitPaneRight, window, cx| {
            this.split(Direction::Right, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitPaneUp, window, cx| {
            this.split(Direction::Up, window, cx);
        }))
        .on_action(cx.listener(|this, _: &SplitPaneDown, window, cx| {
            this.split(Direction::Down, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivatePaneLeft, window, cx| {
            this.activate_pane(Direction::Left, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivatePaneRight, window, cx| {
            this.activate_pane(Direction::Right, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivatePaneUp, window, cx| {
            this.activate_pane(Direction::Up, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ActivatePaneDown, window, cx| {
            this.activate_pane(Direction::Down, window, cx);
        }))
        .on_action(cx.listener(|this, _: &ToggleZoom, _, cx| this.toggle_zoom(cx)))
        .on_action(cx.listener(|this, action: &ActivatePane, window, cx| {
            this.activate_pane_at(action.0, window, cx);
        }))
    }
}

impl Render for FilePane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let layout = self.layout.clone();
        let body = self.render_node(&layout, &mut Vec::new(), true, cx);
        let root = div()
            .id("file-pane")
            .debug_selector(|| "file-pane".to_owned())
            .key_context(FILE_VIEWER_CONTEXT)
            .track_focus(&self.focus);
        Self::on_actions(root, cx)
            .capture_any_mouse_up(cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                if event.button == MouseButton::Left {
                    this.finish_resize(cx);
                }
            }))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_resize(cx)),
            )
            .on_drop(cx.listener(|this, _: &DraggedTab, _, cx| {
                this.drop_target = None;
                cx.notify();
            }))
            .size_full()
            .flex()
            .flex_col()
            .bg(color(style::CONTENT_BACKGROUND))
            .child(body)
    }
}

/// The tooltip of the tab of a file deleted on the disk, as the reference's: the path, a divider
/// and that it shows the last contents (L160).
fn deleted_tooltip(path: SharedString) -> AnyElement {
    v_flex()
        .debug_selector(|| "file-tab-deleted-tooltip".to_owned())
        .gap_1()
        .child(Label::new(path))
        .child(Divider::horizontal())
        .child(
            Label::new(crate::file_tab::FILE_DELETED)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}
