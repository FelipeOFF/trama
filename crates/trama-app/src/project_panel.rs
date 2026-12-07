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
    Entity, FocusHandle, Focusable, KeyContext, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, deferred, uniform_list,
};
use ui::prelude::*;

use trama_runtime::{Settings, SettingsScope};

use crate::project_entry::EntryKind;
use crate::project_tree::{self, Listing, Row, RowKind, View};
use crate::style::{self, color};
use crate::thread_store::ThreadStore;
use crate::{
    CollapseAllEntries, CollapseSelectedEntry, CopyPath, CopyRelativePath, DeleteEntry,
    ExpandSelectedEntry, FoldDirectory, NewDirectory, NewFile, OpenProjectEntry, OpenWithSystem,
    RenameEntry, RevealInFileManager, SelectFirstEntry, SelectLastEntry, SelectNextDirectory,
    SelectNextEntry, SelectPrevDirectory, SelectPrevEntry, UnfoldDirectory,
};

#[path = "project_panel_edit.rs"]
mod edit;
pub use edit::{
    CANCEL, CANNOT_BE_UNDONE, COLLAPSE_ALL, COPY_PATH, COPY_RELATIVE_PATH, DELETE, Editing,
    FOLD_DIRECTORY, MenuItem, NEW_FILE, NEW_FOLDER, OPEN_IN_DEFAULT_APP, RENAME, REVEAL_IN_FINDER,
    UNFOLD_DIRECTORY, delete_question, entry_context_menu, read_only_reason,
};

/// How often the tree reads the disk again while it shows.
pub const REFRESH_INTERVAL: Duration = Duration::from_secs(1);
/// The reference's description of the panel's button.
pub const PROJECT_PANEL_DESCRIPTION: &str = "Shows or hides the project panel.";
pub const LOADING: &str = "Loading project";
pub const NO_FILES: &str = "No files";
pub const UNLOADED: &str = "This project is no longer loaded.";
/// The setting that hides the checkout's `.trama` folder from the tree (L154).
pub const HIDE_TRAMA_DIR_KEY: &str = "project_panel.hide_trama_dir";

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
    /// The open folders and the unfolded ones.
    view: View,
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
            view: View {
                expanded: BTreeSet::from([PathBuf::new()]),
                ..View::default()
            },
            rows: Vec::new(),
        }
    }

    fn rebuild_rows(&mut self) {
        self.rows = match &self.disk {
            Disk::Read(listing) => project_tree::rows(listing, &self.name, &self.view),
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

/// Where "Reveal in Finder" sends an entry, by its absolute path, instead of the system's file
/// manager: a test sets it, since the test platform has no file manager.
#[derive(Clone)]
pub struct FileManager(pub std::rc::Rc<dyn Fn(&Path)>);

impl std::fmt::Debug for FileManager {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FileManager")
    }
}

impl gpui::Global for FileManager {}

/// Shows the entry in the system's file manager, or in the [`FileManager`] a test set.
pub(crate) fn reveal_in_file_manager(path: &Path, cx: &App) {
    match cx.try_global::<FileManager>() {
        Some(manager) => (manager.0)(path),
        None => cx.reveal_path(path),
    }
}

/// The panel, for the thread the window shows.
pub struct ProjectPanel {
    /// The instance's settings file, with `project_panel.*`.
    settings: PathBuf,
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
    /// The field that names a new entry or renames one, while it shows.
    edit: Option<edit::EditState>,
    /// The menu of an entry, where the right click opened it.
    context_menu: Option<(Entity<ui::ContextMenu>, gpui::Point<Pixels>, Subscription)>,
}

/// What the panel asks the window to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectPanelEvent {
    /// Open the file.
    Open(OpenFile),
    /// The entry moved on the disk: the tabs of its files follow it.
    Renamed {
        root: PathBuf,
        from: PathBuf,
        to: PathBuf,
    },
    /// The entry went from the disk: the tabs of its files show it deleted (L160).
    Deleted { root: PathBuf, path: PathBuf },
    /// Show the entry, by its absolute path, in the system's file manager.
    RevealInFileManager(PathBuf),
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
    /// The panel without a thread, with the instance's settings file.
    pub fn new(settings: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            settings,
            store: None,
            tree: None,
            selected: None,
            visible: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            reading: None,
            refresh: None,
            observer: None,
            edit: None,
            context_menu: None,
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
            tree.view.expanded.insert(dir.to_path_buf());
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
        self.edit = None;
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
        let mut view = tree.view.clone();
        let settings = self.settings.clone();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        let read = cx.background_executor().spawn(async move {
            view.hide_trama = hides_trama_dir(&settings);
            project_tree::scan(&root, &view, &stop)
        });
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
                tree.view.expanded.remove(folder);
            } else {
                tree.view.expanded.insert(folder.to_path_buf());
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

    /// What the list shows: the rows, with the field of a new entry at the top of its folder's
    /// children.
    fn slots(&self) -> Vec<Slot> {
        let mut slots: Vec<Slot> = (0..self.rows().len()).map(Slot::Row).collect();
        if let Some(Editing::New { parent, .. }) = self.editing() {
            let at = self
                .rows()
                .iter()
                .position(|row| &row.path == parent)
                .unwrap_or(0);
            let depth = self.rows().get(at).map_or(0, |row| row.depth) + 1;
            slots.insert((at + 1).min(slots.len()), Slot::NewEntry { depth });
        }
        slots
    }

    /// Where the field is among the slots, while it shows.
    fn edit_slot(&self) -> Option<usize> {
        let editing = self.editing()?;
        self.slots().iter().position(|slot| match (slot, editing) {
            (Slot::NewEntry { .. }, Editing::New { .. }) => true,
            (Slot::Row(index), Editing::Rename { path }) => &self.rows()[*index].path == path,
            _ => false,
        })
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let selected = self.selected_index();
        let slots = self.slots();
        range
            .filter_map(|at| match *slots.get(at)? {
                Slot::NewEntry { depth } => Some(self.render_new_entry(depth, cx)),
                Slot::Row(index) => {
                    let row = self.rows().get(index)?;
                    let field = self.render_field(row, cx);
                    Some(
                        render_row(row, index, selected == Some(index), field, cx)
                            .into_any_element(),
                    )
                }
            })
            .collect()
    }

    /// The field in the row being renamed, with its error.
    fn render_field(&self, row: &Row, cx: &Context<Self>) -> Option<AnyElement> {
        let edit = self.edit.as_ref()?;
        match &edit.target {
            Editing::Rename { path } if path == &row.path => Some(self.render_editor(cx)),
            _ => None,
        }
    }

    fn render_editor(&self, _: &Context<Self>) -> AnyElement {
        let Some(edit) = &self.edit else {
            return gpui::Empty.into_any_element();
        };
        let error = edit.error.clone();
        div()
            .debug_selector(|| "project-panel-entry-editor".to_owned())
            .relative()
            .flex_1()
            .min_w_0()
            .border_1()
            .border_color(color(if error.is_some() {
                style::TEXT_ERROR
            } else {
                style::ACCENT
            }))
            .px_1()
            .text_size(px(13.))
            .child(edit.editor.clone())
            .children(error.map(|error| {
                deferred(
                    div()
                        .debug_selector(|| "project-panel-entry-error".to_owned())
                        .absolute()
                        .top(px(ROW_HEIGHT - 2.))
                        .left_0()
                        .right_0()
                        .px_2()
                        .py_1()
                        .bg(color(style::CONTENT_BACKGROUND))
                        .border_1()
                        .border_color(color(style::TEXT_ERROR))
                        .child(Label::new(error).size(LabelSize::Small).color(Color::Error)),
                )
                .with_priority(1)
            }))
            .into_any_element()
    }

    /// The row of the field that names a new entry, at the depth of the folder's children.
    fn render_new_entry(&self, depth: usize, cx: &Context<Self>) -> AnyElement {
        let folder = matches!(
            self.editing(),
            Some(Editing::New {
                kind: EntryKind::Folder,
                ..
            })
        );
        let icon = if folder {
            FileIcons::get_folder_icon(false, Path::new(""), cx)
        } else {
            FileIcons::get_icon(Path::new("file"), cx)
        };
        h_flex()
            .id("project-panel-new-entry")
            .h(px(ROW_HEIGHT))
            .w_full()
            .flex_none()
            .pl(px(indent(depth)))
            .pr_2()
            .gap_1p5()
            .children(icon.map(|icon| {
                Icon::from_path(icon)
                    .size(IconSize::Custom(rems_from_px(ICON_SIZE)))
                    .color(Color::Muted)
            }))
            .child(self.render_editor(cx))
            .into_any_element()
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

/// Whether the setting `project_panel.hide_trama_dir` hides the `.trama` folder; a settings file
/// that does not hold valid settings shows it, with a warning in the log.
fn hides_trama_dir(settings: &Path) -> bool {
    Settings::load([(SettingsScope::Instance, settings)])
        .and_then(|settings| settings.get::<bool>(HIDE_TRAMA_DIR_KEY))
        .inspect_err(|error| {
            tracing::warn!(%error, "the project panel settings could not be read; using the defaults");
        })
        .ok()
        .flatten()
        .unwrap_or(false)
}

/// Whether two paths name the same folder, links resolved.
pub(crate) fn same_folder(a: &Path, b: &Path) -> bool {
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

/// What the list shows at a place: a row of the tree, or the field of a new entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Slot {
    Row(usize),
    NewEntry { depth: usize },
}

fn render_row(
    row: &Row,
    index: usize,
    selected: bool,
    field: Option<AnyElement>,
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
        .map(|this| match field {
            Some(field) => this.child(field),
            None => this.child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(13.))
                    .text_color(color(style::TEXT))
                    .child(row.label.clone()),
            ),
        })
        .on_click(cx.listener(move |this, _, _, cx| this.click(index, cx)))
        .on_mouse_down(
            gpui::MouseButton::Right,
            cx.listener(move |this, event: &gpui::MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.deploy_context_menu(index, event.position, window, cx);
            }),
        )
}

impl Render for ProjectPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.render_state();
        let count = self.slots().len();
        let mut context = KeyContext::default();
        context.add("ProjectPanel");
        if self.edit.is_some() {
            context.add("editing");
        }
        v_flex()
            .id("project-panel")
            .debug_selector(|| "project-panel".to_owned())
            .key_context(context)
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
            .on_action(cx.listener(|this, _: &NewFile, window, cx| {
                this.start_new(EntryKind::File, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewDirectory, window, cx| {
                this.start_new(EntryKind::Folder, window, cx);
            }))
            .on_action(cx.listener(|this, _: &RenameEntry, window, cx| {
                this.start_rename(window, cx);
            }))
            .on_action(cx.listener(|this, _: &DeleteEntry, window, cx| this.delete(window, cx)))
            .on_action(cx.listener(|this, _: &CopyPath, _, cx| this.copy_path(cx)))
            .on_action(cx.listener(|this, _: &CopyRelativePath, _, cx| {
                this.copy_relative_path(cx);
            }))
            .on_action(cx.listener(|this, _: &RevealInFileManager, _, cx| {
                this.reveal_in_file_manager(cx);
            }))
            .on_action(cx.listener(|this, _: &OpenWithSystem, _, cx| this.open_with_system(cx)))
            .on_action(cx.listener(|this, _: &CollapseAllEntries, _, cx| this.collapse_all(cx)))
            .on_action(cx.listener(|this, _: &UnfoldDirectory, _, cx| {
                this.unfold_directory(cx);
            }))
            .on_action(cx.listener(|this, _: &FoldDirectory, _, cx| this.fold_directory(cx)))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                this.confirm_edit(window, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Cancel, window, cx| {
                this.cancel_edit(window, cx);
            }))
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
            .children(self.context_menu.as_ref().map(|(menu, position, _)| {
                deferred(
                    gpui::anchored()
                        .position(*position)
                        .anchor(gpui::Anchor::TopLeft)
                        .child(menu.clone()),
                )
                .with_priority(3)
            }))
    }
}
