//! The Project panel of the right-side drawer (L152, L153): the file tree of the open thread's
//! checkout, as the reference's project panel.
//!
//! The root shows the checkout's name; below it, the children, indented with a vertical guide,
//! each with the icon Zed's icon theme gives its type. A click on a folder opens or closes it,
//! without a chevron; a click on a file opens it. The selection follows the file opened, from the
//! tree, the palette or the transcript. With the focus, the keys of the reference's `ProjectPanel`
//! context move over the rows (§4.6 of `m6-reference-panes.md`). While the panel shows, the tree
//! reads the disk again every [`REFRESH_INTERVAL`], so it follows the changes in the checkout.

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use file_icons::FileIcons;
use gpui::{
    Entity, FocusHandle, Focusable, ScrollStrategy, Subscription, Task, UniformListScrollHandle,
    uniform_list,
};
use ui::prelude::*;

use crate::project_tree::{self, Listing, Row, RowKind};
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::{
    CollapseSelectedEntry, ExpandSelectedEntry, OpenProjectEntry, SelectFirstEntry,
    SelectLastEntry, SelectNextDirectory, SelectNextEntry, SelectPrevDirectory, SelectPrevEntry,
};

/// How often the tree reads the disk again while it shows.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// The reference's description of the panel's button.
pub const PROJECT_PANEL_DESCRIPTION: &str = "Shows or hides the project panel.";
pub const LOADING: &str = "Loading project";
pub const NO_FILES: &str = "No files";
pub const UNLOADED: &str = "This project is no longer loaded.";

/// The height of a row, as image 6.
const ROW_HEIGHT: f32 = 24.0;
/// How far each level goes in, as the reference's.
const INDENT: f32 = 15.0;
/// The room before the root's icon.
const LEFT_PADDING: f32 = 8.0;
const ICON_SIZE: f32 = 14.0;

/// A file the panel opens: the checkout's root and the path relative to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenFile {
    pub root: PathBuf,
    pub path: PathBuf,
}

/// What the disk gave for the tree.
#[derive(Debug, PartialEq, Eq)]
enum Disk {
    /// Before the first read.
    Reading,
    /// The root is not a folder anymore.
    Missing,
    Read(Listing),
}

impl From<Option<Listing>> for Disk {
    fn from(listing: Option<Listing>) -> Self {
        listing.map_or(Self::Missing, Self::Read)
    }
}

/// The tree of a checkout.
#[derive(Debug)]
struct Tree {
    root: PathBuf,
    name: String,
    disk: Disk,
    expanded: BTreeSet<PathBuf>,
    rows: Vec<Row>,
}

impl Tree {
    fn new(root: PathBuf) -> Self {
        let name = root
            .file_name()
            .unwrap_or(root.as_os_str())
            .to_string_lossy()
            .into_owned();
        Self {
            root,
            name,
            disk: Disk::Reading,
            expanded: BTreeSet::from([PathBuf::new()]),
            rows: Vec::new(),
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows = match &self.disk {
            Disk::Read(listing) => project_tree::rows(listing, &self.name, &self.expanded),
            Disk::Reading | Disk::Missing => Vec::new(),
        };
    }
}

struct DiskRead {
    cancelled: Arc<AtomicBool>,
    _task: Task<()>,
}

impl DiskRead {
    fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

impl Drop for DiskRead {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The panel, for the thread the window shows.
pub struct ProjectPanel {
    store: Option<Entity<ThreadStore>>,
    tree: Option<Tree>,
    /// The row the selection is on, by path relative to the root.
    selected: Option<PathBuf>,
    /// Whether the drawer shows the panel, which keeps the tree following the disk.
    visible: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The read of the disk under way, if one is.
    reading: Option<DiskRead>,
    refresh: Option<Task<()>>,
    observer: Option<Subscription>,
}

/// What the panel asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectPanelEvent {
    /// Open the file.
    Open(OpenFile),
}

impl gpui::EventEmitter<ProjectPanelEvent> for ProjectPanel {}

impl Focusable for ProjectPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl std::fmt::Debug for ProjectPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ProjectPanel")
            .field("tree", &self.tree)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl ProjectPanel {
    /// The panel without a thread.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            store: None,
            tree: None,
            selected: None,
            visible: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            reading: None,
            refresh: None,
            observer: None,
        }
    }

    /// Shows the checkout of the store's thread, or nothing without a thread.
    pub fn set_store(&mut self, store: Option<Entity<ThreadStore>>, cx: &mut Context<Self>) {
        if self.store == store {
            return;
        }
        self.observer = store
            .as_ref()
            .map(|store| cx.observe(store, |this, _, cx| this.sync_root(cx)));
        self.store = store;
        self.sync_root(cx);
    }

    /// Whether the drawer shows the panel: while it does, the tree follows the disk.
    pub fn set_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.visible == visible {
            return;
        }
        self.visible = visible;
        if visible {
            self.read_disk(cx);
            self.start_refresh(cx);
        } else {
            self.refresh = None;
            self.cancel_read();
        }
    }

    /// The checkout the tree shows, if the panel has one.
    pub fn root(&self) -> Option<&Path> {
        self.tree.as_ref().map(|tree| tree.root.as_path())
    }

    /// The rows the tree shows, from the root down.
    pub fn rows(&self) -> &[Row] {
        self.tree.as_ref().map_or(&[], |tree| tree.rows.as_slice())
    }

    /// The path of the icon the row shows, from the icon theme.
    pub fn icon(&self, index: usize, cx: &App) -> Option<SharedString> {
        self.rows().get(index).and_then(|row| row_icon(row, cx))
    }

    /// The path of the selected row, relative to the root.
    pub fn selected(&self) -> Option<&Path> {
        self.selected.as_deref()
    }

    /// Selects the file opened elsewhere, from the palette or the transcript, opening the folders
    /// above it. A file outside the checkout leaves the selection as it is.
    pub fn reveal(&mut self, root: &Path, path: &Path, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else { return };
        if !same_folder(&tree.root, root) {
            return;
        }
        let mut ancestor = path.parent();
        while let Some(dir) = ancestor {
            tree.expanded.insert(dir.to_path_buf());
            ancestor = dir.parent();
        }
        self.selected = Some(path.to_path_buf());
        if self.selected_index().is_none() {
            if let Some(tree) = &mut self.tree {
                tree.rebuild_rows();
            }
            self.read_disk(cx);
        }
        if let Some(index) = self.selected_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// Follows the store's place: a new checkout starts a new tree.
    fn sync_root(&mut self, cx: &mut Context<Self>) {
        let target = self
            .store
            .as_ref()
            .and_then(|store| store.read(cx).place())
            .map(|place| place.root.as_path());
        if self.root() == target {
            return;
        }
        self.selected = None;
        self.cancel_read();
        self.scroll = UniformListScrollHandle::new();
        self.tree = target.map(|root| Tree::new(root.to_path_buf()));
        self.read_disk(cx);
        cx.notify();
    }

    /// Reads the tree from the disk, away from the window's thread.
    fn read_disk(&mut self, cx: &Context<Self>) {
        if !self.visible {
            return;
        }
        if self.reading.is_some() {
            self.cancel_read();
            return;
        }
        let Some(tree) = &self.tree else { return };
        let root = tree.root.clone();
        let expanded = tree.expanded.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let read = cx
            .background_executor()
            .spawn(async move { project_tree::scan(&root, &expanded, &stop) });
        let task = cx.spawn(async move |this, cx| {
            let listing = read.await;
            this.update(cx, |this, cx| this.apply(listing, cx)).ok();
        });
        self.reading = Some(DiskRead {
            cancelled,
            _task: task,
        });
    }

    fn cancel_read(&self) {
        if let Some(reading) = &self.reading {
            reading.cancel();
        }
    }

    fn apply(&mut self, listing: Option<Listing>, cx: &mut Context<Self>) {
        let Some(read) = self.reading.take() else {
            return;
        };
        if read.cancelled.load(Ordering::Relaxed) {
            // Keep the read slot until the background task returns, even on checkout switches.
            self.read_disk(cx);
            return;
        }
        let Some(tree) = &mut self.tree else { return };
        let disk = Disk::from(listing);
        if tree.disk == disk {
            return;
        }
        let was_visible = self
            .selected
            .as_ref()
            .is_some_and(|selected| tree.rows.iter().any(|row| &row.path == selected));
        tree.disk = disk;
        tree.rebuild_rows();
        if !was_visible && let Some(index) = self.selected_index() {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
        }
        cx.notify();
    }

    fn start_refresh(&mut self, cx: &Context<Self>) {
        self.refresh = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REFRESH_INTERVAL).await;
                let Ok(()) = this.update(cx, |this, cx| {
                    if this.reading.is_none() {
                        this.read_disk(cx);
                    }
                }) else {
                    return;
                };
            }
        }));
    }

    fn selected_index(&self) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        self.rows().iter().position(|row| row.path == *selected)
    }

    fn select_index(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(row) = self.rows().get(index) else {
            return;
        };
        self.selected = Some(row.path.clone());
        self.scroll.scroll_to_item(index, ScrollStrategy::Top);
        cx.notify();
    }

    /// Opens or closes the folder of the row.
    fn toggle_dir(&mut self, row: &Row, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else { return };
        let first = row.fold_start.as_deref().unwrap_or(&row.path);
        let folders = row
            .path
            .ancestors()
            .take_while(|path| path.starts_with(first));
        for folder in folders {
            if row.kind.is_expanded() {
                tree.expanded.remove(folder);
            } else {
                tree.expanded.insert(folder.to_path_buf());
            }
        }
        tree.rebuild_rows();
        self.read_disk(cx);
        cx.notify();
    }

    /// A click on a row: a folder opens or closes, and a file opens.
    pub fn click(&mut self, index: usize, cx: &mut Context<Self>) {
        self.select_index(index, cx);
        self.open_selected(cx);
    }

    /// ↩: opens or closes the selected folder, or opens the selected file.
    fn open_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows()[index].clone();
        if row.kind.is_dir() {
            self.toggle_dir(&row, cx);
        } else if let Some(tree) = &self.tree {
            cx.emit(ProjectPanelEvent::Open(OpenFile {
                root: tree.root.clone(),
                path: row.path,
            }));
        }
    }

    /// ↓ and ↑: the next or the previous row, without going around; without a selection, the
    /// first.
    fn select_by(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.rows().len();
        if count == 0 {
            return;
        }
        let next = match (self.selected_index(), forward) {
            (Some(at), true) => (at + 1).min(count - 1),
            (Some(at), false) => at.saturating_sub(1),
            (None, _) => 0,
        };
        self.select_index(next, cx);
    }

    /// Home and End.
    fn select_edge(&mut self, last: bool, cx: &mut Context<Self>) {
        let count = self.rows().len();
        if count > 0 {
            self.select_index(if last { count - 1 } else { 0 }, cx);
        }
    }

    /// ⌃↓ and ⌃↑: the next or previous folder, wrapping at either end.
    fn select_directory(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows = self.rows();
        if rows.is_empty() {
            return;
        }
        let at = self.selected_index().unwrap_or(0);
        let is_directory = |&index: &usize| rows[index].kind.is_dir();
        let found = if forward {
            (at + 1..rows.len()).chain(0..=at).find(is_directory)
        } else {
            (0..at)
                .rev()
                .chain((at..rows.len()).rev())
                .find(is_directory)
        };
        if let Some(index) = found {
            self.select_index(index, cx);
        }
    }

    /// →: opens the selected folder, or goes to its first child when it is open.
    fn expand_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows()[index].clone();
        match row.kind {
            RowKind::File => {}
            kind if kind.is_expanded() => {
                if self
                    .rows()
                    .get(index + 1)
                    .is_some_and(|next| next.depth > row.depth)
                {
                    self.select_index(index + 1, cx);
                }
            }
            _ => self.toggle_dir(&row, cx),
        }
    }

    /// ←: closes the selected folder, or goes to the folder above the row.
    fn collapse_selected(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows()[index].clone();
        if row.kind.is_expanded() {
            self.toggle_dir(&row, cx);
            return;
        }
        if let Some(parent) = (0..index)
            .rev()
            .find(|&above| self.rows()[above].depth < row.depth)
        {
            self.select_index(parent, cx);
        }
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let selected = self.selected_index();
        range
            .filter_map(|index| {
                let row = self.rows().get(index)?;
                Some(render_row(row, index, selected == Some(index), cx).into_any_element())
            })
            .collect()
    }

    fn render_state(&self) -> Option<&'static str> {
        let tree = self.tree.as_ref()?;
        Some(match &tree.disk {
            Disk::Reading => LOADING,
            Disk::Missing => UNLOADED,
            Disk::Read(listing) if listing.is_empty() => NO_FILES,
            Disk::Read(_) => return None,
        })
    }
}

/// Whether two paths name the same folder, links resolved.
fn same_folder(a: &Path, b: &Path) -> bool {
    a == b
        || matches!(
            (a.canonicalize(), b.canonicalize()),
            (Ok(a), Ok(b)) if a == b
        )
}

/// The icon theme's icons, read once per frame.
fn row_icon(row: &Row, cx: &App) -> Option<SharedString> {
    match row.kind {
        RowKind::Root { expanded } | RowKind::Dir { expanded } => {
            FileIcons::get_folder_icon(expanded, &row.path, cx)
        }
        RowKind::File => FileIcons::get_icon(&row.path, cx),
    }
}

/// Where the icon of a row at the depth starts.
fn indent(depth: usize) -> f32 {
    let depth = f32::from(u16::try_from(depth).unwrap_or(u16::MAX));
    INDENT.mul_add(depth, LEFT_PADDING)
}

fn render_row(
    row: &Row,
    index: usize,
    selected: bool,
    cx: &Context<ProjectPanel>,
) -> impl IntoElement {
    let icon = row_icon(row, cx);
    let selector = format!("project-entry-{}", row.path.display());
    let guides = (1..=row.depth)
        .map(|level| {
            let selector = format!("{selector}-guide-{level}");
            div()
                .debug_selector(move || selector)
                .absolute()
                .top_0()
                .h_full()
                .w(px(1.))
                .left(px(indent(level - 1) + ICON_SIZE / 2.))
                .bg(color(style::BORDER_VARIANT))
        })
        .collect::<Vec<_>>();
    h_flex()
        .id(("project-entry", index))
        .debug_selector(move || selector)
        .relative()
        .h(px(ROW_HEIGHT))
        .w_full()
        .flex_none()
        .pl(px(indent(row.depth)))
        .pr_2()
        .gap_1p5()
        .cursor_pointer()
        .when(selected, |this| {
            let selector = format!("project-entry-{}-selected", row.path.display());
            this.bg(color(style::ROW_SELECTED))
                .child(div().debug_selector(move || selector))
        })
        .when(!selected, |this| {
            this.hover(|this| this.bg(color(style::ROW_HOVER)))
        })
        .children(guides)
        .children(icon.map(|icon| {
            Icon::from_path(icon)
                .size(IconSize::Custom(rems_from_px(ICON_SIZE)))
                .color(Color::Muted)
        }))
        .child(
            div()
                .min_w_0()
                .truncate()
                .text_size(px(13.))
                .text_color(color(style::TEXT))
                .child(row.label.clone()),
        )
        .on_click(cx.listener(move |this, _, _, cx| this.click(index, cx)))
}

impl Render for ProjectPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.render_state();
        let count = self.rows().len();
        v_flex()
            .id("project-panel")
            .debug_selector(|| "project-panel".to_owned())
            .key_context("ProjectPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNextEntry, _, cx| this.select_by(true, cx)))
            .on_action(cx.listener(|this, _: &SelectPrevEntry, _, cx| this.select_by(false, cx)))
            .on_action(cx.listener(|this, _: &SelectFirstEntry, _, cx| this.select_edge(false, cx)))
            .on_action(cx.listener(|this, _: &SelectLastEntry, _, cx| this.select_edge(true, cx)))
            .on_action(cx.listener(|this, _: &SelectNextDirectory, _, cx| {
                this.select_directory(true, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectPrevDirectory, _, cx| {
                this.select_directory(false, cx);
            }))
            .on_action(cx.listener(|this, _: &ExpandSelectedEntry, _, cx| {
                this.expand_selected(cx);
            }))
            .on_action(cx.listener(|this, _: &CollapseSelectedEntry, _, cx| {
                this.collapse_selected(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenProjectEntry, _, cx| this.open_selected(cx)))
            .on_click(cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
            }))
            .size_full()
            .py_1()
            .map(|this| match state {
                Some(text) => this.child(
                    div()
                        .debug_selector(move || format!("project-panel-state-{text}"))
                        .px_3()
                        .py_2()
                        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted)),
                ),
                None if count > 0 => this.child(
                    uniform_list(
                        "project-panel-entries",
                        count,
                        cx.processor(Self::render_rows),
                    )
                    .track_scroll(&self.scroll)
                    .size_full(),
                ),
                None => this,
            })
    }
}
