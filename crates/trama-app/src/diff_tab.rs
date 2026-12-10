//! The review diff of the thread (#206, L149), as the reference's `DiffItem` and `DiffView`.
//!
//! The tab "Changes" of the file pane shows the thread's changes against the comparison base,
//! always unified. The bar has the base selector ("Since <branch>" or "Since Last Commit"), the
//! branch picker with Branch, the project filter when the thread has more than one project, and
//! the lines added and deleted. Below it, each file has a header with its path, its counts,
//! "Collapse File" / "Expand File" and "Open File"; then its excerpts, each change with its
//! context, and between them the hidden lines, which "Expand Excerpt" reveals six at a time from
//! either end. A cursor goes over the rows with the keys of the reference's `DiffView` context:
//! ⌘[ and ⌘] go to the previous and the next file, ⇥ folds or unfolds the file of the cursor (↩
//! too, on a folded one), ⇧⇥ every file, ⇧↩ expands the excerpt of the cursor and ⌥↩ opens the
//! file at the cursor's line.
//!
//! The base can also be the thread's last turn (#207), and ⌥⇥ cycles the bases. Each file has the
//! reference's seen box: a file marked as seen folds, and the mark holds while the file stays as it
//! was marked; the bar shows how many files are seen, and its "…" has Collapse / Expand All Files,
//! Mark All as Seen / Unseen and Show / Hide Comments. ⌘⌥Y and ⌘⇧Y mark the file of the cursor
//! and every file.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{
    Entity, FocusHandle, Focusable, KeyContext, ListHorizontalSizingBehavior, ScrollStrategy,
    Subscription, Task, UniformListScrollHandle, WeakEntity, uniform_list,
};
use trama_core::CheckoutId;
use trama_runtime::{DiffBase, FileDiff, LineCounts, Side};
use ui::{ButtonLike, ContextMenu, PopoverMenu, Tooltip, prelude::*};

use crate::changes_panel::diff_stat;
use crate::diff_rows::{self, Line, LineKind, Revealed};
use crate::file_pane::{FilePane, FilePaneEvent};
use crate::file_tab::FileRef;
use crate::style::{self, color};
use crate::thread_changes::{self, Loaded, ThreadChanges};
use crate::{
    CycleDiffBase, ExpandExcerpts, NextDiffFile, OpenDiffFile, PreviousDiffFile,
    ToggleDiffFileFold, ToggleDiffFileFolds, ToggleDiffFileSeen, ToggleDiffFilesSeen,
};

/// The key context of the tab, as the reference's.
pub const DIFF_VIEW_CONTEXT: &str = "DiffView";
/// The tab's title, as the reference's `DiffItem` ("Review Changes" is the action that opens it).
pub const CHANGES_TAB: &str = "Changes";
/// The base selector, as the reference's: "Since <base>".
pub const CHANGE_COMPARISON_BASE: &str = "Change comparison base";
pub const SINCE: &str = "Since";
pub const BRANCH: &str = "Branch";
pub const LAST_COMMIT: &str = "Last Commit";
pub const LAST_TURN: &str = "Last Turn";
/// The branch picker, as the reference's.
pub const CHANGE_COMPARISON_BRANCH: &str = "Change comparison branch";
pub const YOUR_CHECKOUT: &str = "Your Checkout";
pub const LOOKING_FOR_BRANCHES: &str = "Looking for local branches";
pub const COULD_NOT_LOAD_BRANCHES: &str = "Couldn't load local branches: ";
/// The project filter, as the reference's.
pub const FILTER_BY_PROJECT: &str = "Filter by project";
pub const ALL_PROJECTS: &str = "All Projects";
pub const UNAVAILABLE_PROJECT: &str = "Unavailable Project";
/// A file's header, as the reference's.
pub const COLLAPSE_FILE: &str = "Collapse File";
pub const EXPAND_FILE: &str = "Expand File";
pub const OPEN_FILE: &str = "Open File";
pub const EXPAND_EXCERPT: &str = "Expand Excerpt";
pub const BINARY: &str = "(binary)";
/// The seen marks (#207), as the reference's `seen-checkbox` and `diff-seen-progress`.
pub const MARK_FILE_AS_SEEN: &str = "Mark File as Seen";
pub const MARK_FILE_AS_UNSEEN: &str = "Mark File as Unseen";
/// "…" (Display Options) of the diff, as the reference's `diff-display-options`.
pub const DISPLAY_OPTIONS: &str = "Display Options";
pub const COLLAPSE_ALL_FILES: &str = "Collapse All Files";
pub const EXPAND_ALL_FILES: &str = "Expand All Files";
pub const MARK_ALL_AS_SEEN: &str = "Mark All as Seen";
pub const MARK_ALL_AS_UNSEEN: &str = "Mark All as Unseen";
pub const SHOW_COMMENTS: &str = "Show Comments";
pub const HIDE_COMMENTS: &str = "Hide Comments";

/// The progress of the review, "N/M", as the reference's `diff-seen-progress`.
pub fn seen_progress_text(seen: usize, total: usize) -> String {
    format!("{seen}/{total}")
}

/// The tooltip of the progress: "N of M files seen".
pub fn seen_progress_tooltip(seen: usize, total: usize) -> String {
    format!("{seen} of {total} files seen")
}

const ROW_HEIGHT: f32 = 22.0;
const GUTTER_WIDTH: f32 = 44.0;

/// A file of the diff, with its project.
#[derive(Debug, Clone)]
struct DiffFile {
    checkout: CheckoutId,
    root: PathBuf,
    /// The project's name, before the path, when the thread has more than one.
    project: Option<String>,
    diff: Arc<FileDiff>,
    lines: Arc<[Line]>,
    old_lines: Arc<[String]>,
    new_lines: Arc<[String]>,
}

impl DiffFile {
    fn key(&self) -> (CheckoutId, PathBuf) {
        (self.checkout, self.diff.path.clone())
    }

    fn text(&self, line: &Line) -> &str {
        match (line.kind, line.old, line.new) {
            (LineKind::Deleted, Some(old), _) => self.old_lines.get(old),
            (_, _, Some(new)) => self.new_lines.get(new),
            _ => None,
        }
        .map_or("", String::as_str)
    }
}

/// A row of the tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffRow {
    /// A project whose diff could not be made, with the reference's text.
    ProjectError { name: String, text: &'static str },
    /// The header of the file at the index.
    Header(usize),
    /// A line of the file, by its place among the file's lines.
    Line { file: usize, line: usize },
    /// Hidden lines of the file.
    Gap {
        file: usize,
        hidden: Range<usize>,
        above: bool,
        below: bool,
    },
    /// "(binary)", for a file that is not text.
    Binary(usize),
}

impl DiffRow {
    const fn file(&self) -> Option<usize> {
        match self {
            Self::Header(file)
            | Self::Line { file, .. }
            | Self::Gap { file, .. }
            | Self::Binary(file) => Some(*file),
            Self::ProjectError { .. } => None,
        }
    }
}

/// The branches the picker lists.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Branches {
    Looking,
    Found(Vec<String>),
    Failed(String),
}

/// The tab.
pub struct DiffTab {
    changes: Entity<ThreadChanges>,
    pane: WeakEntity<FilePane>,
    files: Vec<DiffFile>,
    /// The projects whose diff could not be made, when the thread has more than one.
    errors: Vec<DiffRow>,
    folded: HashSet<(CheckoutId, PathBuf)>,
    revealed: HashMap<(CheckoutId, PathBuf), Revealed>,
    rows: Vec<DiffRow>,
    widest_row: Option<usize>,
    /// The row of the cursor.
    cursor: usize,
    branches: Branches,
    loading_branches: Option<Task<()>>,
    branch_popover: Option<WeakEntity<ContextMenu>>,
    /// Whether the comments on the diff show ("Show Comments" / "Hide Comments").
    comments_shown: bool,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    _observer: Subscription,
}

impl std::fmt::Debug for DiffTab {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DiffTab")
            .field("rows", &self.rows.len())
            .field("cursor", &self.cursor)
            .finish_non_exhaustive()
    }
}

impl Focusable for DiffTab {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl DiffTab {
    pub fn new(
        changes: Entity<ThreadChanges>,
        pane: WeakEntity<FilePane>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let observer = cx.observe(&changes, |this, _, cx| this.rebuild(cx));
        let mut tab = Self {
            changes,
            pane,
            files: Vec::new(),
            errors: Vec::new(),
            folded: HashSet::new(),
            revealed: HashMap::new(),
            rows: Vec::new(),
            widest_row: None,
            cursor: 0,
            branches: Branches::Looking,
            loading_branches: None,
            branch_popover: None,
            comments_shown: true,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            _observer: observer,
        };
        tab.rebuild(cx);
        tab
    }

    /// The thread's changes the tab shows.
    pub const fn changes(&self) -> &Entity<ThreadChanges> {
        &self.changes
    }

    /// The local branches the picker found, once it read them.
    pub fn local_branches(&self) -> Option<&[String]> {
        match &self.branches {
            Branches::Found(branches) => Some(branches),
            Branches::Looking | Branches::Failed(_) => None,
        }
    }

    pub fn open_branch_menu(&self) -> Option<Entity<ContextMenu>> {
        self.branch_popover.as_ref()?.upgrade()
    }

    /// The rows the tab shows.
    pub fn rows(&self) -> &[DiffRow] {
        &self.rows
    }

    /// The row of the cursor.
    pub const fn cursor(&self) -> usize {
        self.cursor
    }

    /// The paths of the files, in order, with their projects.
    pub fn files(&self) -> Vec<(CheckoutId, PathBuf)> {
        self.files.iter().map(DiffFile::key).collect()
    }

    /// Whether the file is folded.
    pub fn is_folded(&self, checkout: CheckoutId, path: &Path) -> bool {
        self.folded.contains(&(checkout, path.to_path_buf()))
    }

    /// The file and line the cursor is on: the file's index and the line's kind and numbers.
    pub fn cursor_line(&self) -> Option<(usize, Line)> {
        match self.rows.get(self.cursor)? {
            DiffRow::Line { file, line } => Some((*file, self.files[*file].lines[*line])),
            _ => None,
        }
    }

    /// The text of a line row, for the tests and the screenshots.
    pub fn line_text(&self, row: usize) -> Option<&str> {
        match self.rows.get(row)? {
            DiffRow::Line { file, line } => {
                let file = &self.files[*file];
                Some(file.text(&file.lines[*line]))
            }
            _ => None,
        }
    }

    /// The lines added and deleted in the files the tab shows.
    pub fn counts(&self) -> LineCounts {
        let mut counts = LineCounts::default();
        for file in &self.files {
            counts += file.diff.counts;
        }
        counts
    }

    /// The text the tab shows instead of files, if any.
    pub fn state_text(&self, cx: &App) -> Option<&'static str> {
        let changes = self.changes.read(cx);
        match changes.loaded() {
            Loaded::Resolving => Some(thread_changes::RESOLVING_BASE),
            Loaded::Failed(_) => Some(thread_changes::DIFF_UNREADABLE),
            Loaded::Ready(_) => self.rows.is_empty().then_some(thread_changes::NO_CHANGES),
        }
    }

    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let changes = self.changes.read(cx);
        let several = changes.has_projects();
        let previous: HashMap<_, _> = self
            .files
            .iter()
            .map(|file| ((file.checkout, file.diff.path.as_path()), file))
            .collect();
        let mut files = Vec::new();
        let mut errors = Vec::new();
        for project in changes.projects() {
            match &project.changes {
                Ok(changed) => files.extend(changed.iter().map(|diff| {
                    // The same file keeps its split lines while it does not change.
                    let known = previous
                        .get(&(project.checkout, diff.path.as_path()))
                        .filter(|file| file.root == project.root && *file.diff == *diff);
                    let mut file = known.map_or_else(
                        || DiffFile {
                            checkout: project.checkout,
                            root: project.root.clone(),
                            project: None,
                            lines: diff_rows::lines(diff).into(),
                            old_lines: split(&diff.old),
                            new_lines: split(&diff.new),
                            diff: Arc::new(diff.clone()),
                        },
                        |file| (*file).clone(),
                    );
                    file.project = several.then(|| project.name.clone());
                    file
                })),
                Err(error) => errors.push(DiffRow::ProjectError {
                    name: project.name.clone(),
                    text: thread_changes::error_text(error),
                }),
            }
        }
        // The only project's error shows instead of the rows.
        if !several && files.is_empty() {
            errors.clear();
        }
        let cursor = self.rows.get(self.cursor).and_then(|row| {
            let file = row.file()?;
            let offset = self.cursor - self.header_of(file)?;
            Some((self.files.get(file)?.key(), offset))
        });
        self.files = files;
        self.errors = errors;
        self.layout_rows();
        // The cursor stays on its file when the diff is read again.
        self.cursor = cursor
            .and_then(|(key, offset)| {
                let file = self.files.iter().position(|file| file.key() == key)?;
                let header = self.header_of(file)?;
                let end = self.rows[header + 1..]
                    .iter()
                    .position(|row| matches!(row, DiffRow::Header(_)))
                    .map_or(self.rows.len(), |next| header + 1 + next);
                Some((header + offset).min(end - 1))
            })
            .unwrap_or(self.cursor)
            .min(self.rows.len().saturating_sub(1));
        cx.notify();
    }

    /// The error of the only project, when its diff could not be made.
    pub fn project_error(&self, cx: &App) -> Option<&'static str> {
        let changes = self.changes.read(cx);
        let projects = changes.projects();
        match projects.as_slice() {
            [only] => only.changes.as_ref().err().map(thread_changes::error_text),
            _ => None,
        }
    }

    fn layout_rows(&mut self) {
        let mut rows = self.errors.clone();
        for (index, file) in self.files.iter().enumerate() {
            rows.push(DiffRow::Header(index));
            if self.folded.contains(&file.key()) {
                continue;
            }
            if file.diff.old == Side::Binary || file.diff.new == Side::Binary {
                rows.push(DiffRow::Binary(index));
                continue;
            }
            let revealed = self.revealed.get(&file.key()).cloned().unwrap_or_default();
            for row in diff_rows::rows(&file.lines, &revealed) {
                rows.push(match row {
                    diff_rows::Row::Line(line) => DiffRow::Line { file: index, line },
                    diff_rows::Row::Gap {
                        hidden,
                        above,
                        below,
                    } => DiffRow::Gap {
                        file: index,
                        hidden,
                        above,
                        below,
                    },
                });
            }
        }
        self.rows = rows;
        self.widest_row = self
            .rows
            .iter()
            .enumerate()
            .filter_map(|(index, row)| {
                let DiffRow::Line { file, line } = *row else {
                    return None;
                };
                let file = &self.files[file];
                Some((index, file.text(&file.lines[line]).len()))
            })
            .max_by_key(|&(_, len)| len)
            .map(|(index, _)| index);
    }

    /// Lays the rows out again with the cursor on the same row, or as near as there is.
    fn layout_keeping_cursor(&mut self) {
        let at = self.rows.get(self.cursor).cloned();
        let cursor = self.cursor;
        self.layout_rows();
        self.cursor = at
            .and_then(|at| self.rows.iter().position(|row| *row == at))
            .unwrap_or(cursor)
            .min(self.rows.len().saturating_sub(1));
    }

    fn relayout(&mut self, cx: &mut Context<Self>) {
        let key = self
            .rows
            .get(self.cursor)
            .and_then(DiffRow::file)
            .map(|file| self.files[file].key());
        self.layout_rows();
        if let Some(header) = key.and_then(|key| self.header_of_key(&key)) {
            self.cursor = header;
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
        cx.notify();
    }

    fn header_of_key(&self, key: &(CheckoutId, PathBuf)) -> Option<usize> {
        let file = self.files.iter().position(|file| file.key() == *key)?;
        self.header_of(file)
    }

    fn header_of(&self, file: usize) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| *row == DiffRow::Header(file))
    }

    fn move_cursor(&mut self, row: usize, cx: &mut Context<Self>) {
        if self.rows.is_empty() {
            return;
        }
        self.cursor = row.min(self.rows.len() - 1);
        self.scroll
            .scroll_to_item(self.cursor, ScrollStrategy::Nearest);
        cx.notify();
    }

    /// Shows the file from its header, with the cursor on it, as a click in the Changes panel
    /// does. A folded file unfolds.
    pub fn reveal(&mut self, checkout: CheckoutId, path: &Path, cx: &mut Context<Self>) {
        let key = (checkout, path.to_path_buf());
        if self.folded.remove(&key) {
            self.relayout(cx);
        }
        if let Some(header) = self.header_of_key(&key) {
            self.cursor = header;
            self.scroll.scroll_to_item(header, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// ↓ and ↑: the next or the previous row.
    pub fn move_by(&mut self, forward: bool, cx: &mut Context<Self>) {
        let row = if forward {
            self.cursor + 1
        } else {
            self.cursor.saturating_sub(1)
        };
        self.move_cursor(row, cx);
    }

    /// ⌘] and ⌘[, as the reference's: the cursor goes to the first line of the next or the
    /// previous file, its header.
    pub fn go_to_file(&mut self, forward: bool, cx: &mut Context<Self>) {
        let current = self.rows.get(self.cursor).and_then(DiffRow::file);
        let target = match (current, forward) {
            (None, true) => Some(0),
            (Some(file), true) => Some(file + 1),
            (Some(file), false) => file.checked_sub(1),
            (None, false) => None,
        };
        if let Some(header) = target.and_then(|file| self.header_of(file)) {
            self.cursor = header;
            self.scroll.scroll_to_item(header, ScrollStrategy::Top);
            cx.notify();
        }
    }

    /// "Collapse File" / "Expand File", and ⇥ on the file of the cursor.
    pub fn toggle_fold(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(key) = self.files.get(file).map(DiffFile::key) else {
            return;
        };
        if !self.folded.remove(&key) {
            self.folded.insert(key);
        }
        self.relayout(cx);
    }

    fn toggle_cursor_fold(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = self.rows.get(self.cursor).and_then(DiffRow::file) {
            self.toggle_fold(file, cx);
        }
    }

    /// ⇧⇥: folds every file, or unfolds them all when every one is folded.
    pub fn toggle_all_folds(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<_> = self.files.iter().map(DiffFile::key).collect();
        if keys.iter().all(|key| self.folded.contains(key)) {
            self.folded.clear();
        } else {
            self.folded.extend(keys);
        }
        self.relayout(cx);
    }

    /// Whether every file is folded, so "…" offers "Expand All Files".
    pub fn all_folded(&self) -> bool {
        !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|file| self.folded.contains(&file.key()))
    }

    /// Whether the file is marked as seen at its revision now.
    pub fn is_seen(&self, checkout: CheckoutId, path: &Path, cx: &App) -> bool {
        self.changes.read(cx).is_seen(checkout, path)
    }

    /// Whether every file is seen, so "…" offers "Mark All as Unseen".
    pub fn all_seen(&self, cx: &App) -> bool {
        let changes = self.changes.read(cx);
        !self.files.is_empty()
            && self
                .files
                .iter()
                .all(|file| changes.is_seen(file.checkout, &file.diff.path))
    }

    /// "Mark File as Seen" / "Unseen" on the file at the index. A file marked as seen folds, and
    /// one marked as unseen unfolds.
    pub fn toggle_seen(&mut self, file: usize, cx: &mut Context<Self>) {
        let Some(key) = self.files.get(file).map(DiffFile::key) else {
            return;
        };
        let seen = !self.changes.read(cx).is_seen(key.0, &key.1);
        self.mark_seen(vec![key], seen, cx);
    }

    fn toggle_cursor_seen(&mut self, cx: &mut Context<Self>) {
        if let Some(file) = self.rows.get(self.cursor).and_then(DiffRow::file) {
            self.toggle_seen(file, cx);
        }
    }

    /// "Mark All as Seen" / "Mark All as Unseen": every file seen, or every one unseen when all
    /// are.
    pub fn toggle_all_seen(&mut self, cx: &mut Context<Self>) {
        let seen = !self.all_seen(cx);
        let keys = self.files.iter().map(DiffFile::key).collect();
        self.mark_seen(keys, seen, cx);
    }

    fn mark_seen(&mut self, keys: Vec<(CheckoutId, PathBuf)>, seen: bool, cx: &mut Context<Self>) {
        for key in &keys {
            if seen {
                self.folded.insert(key.clone());
            } else {
                self.folded.remove(key);
            }
        }
        self.changes
            .update(cx, |changes, cx| changes.set_seen(&keys, seen, cx));
        self.relayout(cx);
    }

    /// Whether the comments on the diff show.
    pub const fn comments_shown(&self) -> bool {
        self.comments_shown
    }

    /// "Show Comments" / "Hide Comments".
    pub fn toggle_comments(&mut self, cx: &mut Context<Self>) {
        self.comments_shown = !self.comments_shown;
        cx.notify();
    }

    /// "Cycle Diff Base": the next base in the selector's order.
    pub fn cycle_base(&mut self, cx: &mut Context<Self>) {
        let next = next_base(self.changes.read(cx).base());
        self.set_base(next, cx);
    }

    /// "Expand Excerpt": reveals the hidden lines at the gap's top or bottom.
    pub fn expand(&mut self, row: usize, up: bool, cx: &mut Context<Self>) {
        let Some(DiffRow::Gap { file, hidden, .. }) = self.rows.get(row).cloned() else {
            return;
        };
        let range = if up {
            diff_rows::expand_up(&hidden)
        } else {
            diff_rows::expand_down(&hidden)
        };
        let key = self.files[file].key();
        self.revealed.entry(key).or_default().reveal(range);
        self.layout_keeping_cursor();
        cx.notify();
    }

    /// ⌥↩ on a gap expands it, as the reference's `ExpandExcerpts`.
    fn expand_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.rows.get(self.cursor).and_then(DiffRow::file) else {
            return;
        };
        // The gaps that bound the excerpt of the cursor, or the gap the cursor is on.
        let bound = |row: &DiffRow| matches!(row, DiffRow::Gap { .. } | DiffRow::Header(_));
        let above = self.rows[..=self.cursor].iter().rposition(bound);
        let below = self.rows[self.cursor..]
            .iter()
            .position(bound)
            .map(|at| self.cursor + at);
        let mut ranges = Vec::new();
        for (row, up) in [(above, true), (below, false)] {
            if let Some(DiffRow::Gap { hidden, .. }) = row.and_then(|row| self.rows.get(row)) {
                ranges.push(if up {
                    diff_rows::expand_up(hidden)
                } else {
                    diff_rows::expand_down(hidden)
                });
            }
        }
        let key = self.files[file].key();
        let revealed = self.revealed.entry(key).or_default();
        for range in ranges {
            revealed.reveal(range);
        }
        self.layout_keeping_cursor();
        cx.notify();
    }

    /// "Open File" and ⌥↩: opens the file in a tab, at the line of the cursor on the working
    /// tree's side, or at the nearest one.
    pub fn open_file_at_cursor(&mut self, cx: &mut Context<Self>) {
        let Some(file) = self.rows.get(self.cursor).and_then(DiffRow::file) else {
            return;
        };
        let row = match &self.rows[self.cursor] {
            DiffRow::Line { line, .. } => self.files[file].lines[..=*line]
                .iter()
                .rev()
                .find_map(|line| line.new)
                .or(Some(0)),
            _ => None,
        };
        self.open_file(file, row, cx);
    }

    fn open_file(&self, file: usize, row: Option<usize>, cx: &mut Context<Self>) {
        let Some(file) = self.files.get(file) else {
            return;
        };
        let file = FileRef::local(file.root.clone(), file.diff.path.clone());
        let row = row.and_then(|row| u32::try_from(row).ok());
        self.pane
            .update(cx, |_, cx| cx.emit(FilePaneEvent::OpenFile { file, row }))
            .ok();
    }

    /// Chooses the comparison base.
    pub fn set_base(&mut self, base: DiffBase, cx: &mut Context<Self>) {
        self.changes
            .update(cx, |changes, cx| changes.set_base(base, cx));
    }

    /// Reads the local branches of the first project, for the picker.
    fn load_branches(
        &mut self,
        checkout: CheckoutId,
        menu: WeakEntity<ContextMenu>,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let changes = self.changes.read(cx);
        let (runtime, thread) = (changes.host().runtime().clone(), changes.thread());
        let read = changes
            .host()
            .spawn(async move { runtime.local_branches(thread, checkout).await });
        self.loading_branches = Some(cx.spawn_in(window, async move |this, cx| {
            let found = match read.await {
                Ok(Ok(branches)) => Branches::Found(branches),
                Ok(Err(error)) => Branches::Failed(error.to_string()),
                Err(error) => Branches::Failed(error.to_string()),
            };
            this.update_in(cx, |this, _, cx| {
                this.branches = found;
                this.loading_branches = None;
                cx.notify();
            })
            .ok();
            menu.update_in(cx, ContextMenu::rebuild).ok();
        }));
    }

    fn render_rows(
        &mut self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let focused = self.focus.contains_focused(window, cx);
        range
            .filter_map(|index| {
                let row = self.rows.get(index)?;
                let cursor = focused && index == self.cursor;
                Some(self.render_row(row, index, cursor, cx))
            })
            .collect()
    }

    fn render_row(
        &self,
        row: &DiffRow,
        index: usize,
        cursor: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let element = match row {
            DiffRow::ProjectError { name, text } => h_flex()
                .px_2()
                .gap_2()
                .child(Label::new(name.clone()).size(LabelSize::Small))
                .child(
                    div()
                        .debug_selector(move || format!("diff-project-error-{text}"))
                        .child(Label::new(*text).size(LabelSize::Small).color(Color::Muted)),
                )
                .into_any_element(),
            DiffRow::Header(file) => self.render_header(*file, cx),
            DiffRow::Line { file, line } => self.render_line(*file, *line, cx),
            DiffRow::Gap {
                file,
                hidden,
                above,
                below,
            } => render_gap(index, *file, hidden.len(), *above, *below, cx),
            DiffRow::Binary(_) => div()
                .pl(px(GUTTER_WIDTH.mul_add(2., 8.)))
                .child(
                    Label::new(BINARY)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        };
        let width = if matches!(row, DiffRow::Line { .. }) {
            None
        } else {
            let scroll = &self.scroll.0.borrow().base_handle;
            let width = scroll.bounds().size.width;
            (width > px(0.)).then(|| (width, -scroll.offset().x))
        };
        div()
            .id(("diff-row", index))
            .h(px(ROW_HEIGHT))
            .w_full()
            .relative()
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .when_some(width, |this, (width, left)| this.w(width).ml(left))
                    .child(element),
            )
            .when(cursor, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("diff-cursor-{index}"))
                        .absolute()
                        .top_0()
                        .left_0()
                        .h_full()
                        .w(px(2.))
                        .bg(color(style::ACCENT)),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.cursor = index;
                cx.notify();
            }))
            .into_any_element()
    }

    fn render_header(&self, index: usize, cx: &Context<Self>) -> AnyElement {
        let file = &self.files[index];
        let path = file.diff.path.display().to_string();
        let shown = file
            .diff
            .old_path
            .as_ref()
            .map_or_else(|| path.clone(), |old| format!("{} → {path}", old.display()));
        let shown = file
            .project
            .as_ref()
            .map_or_else(|| shown.clone(), |project| format!("{project}/{shown}"));
        let folded = self.folded.contains(&file.key());
        let (icon, tooltip) = if folded {
            (IconName::ChevronRight, EXPAND_FILE)
        } else {
            (IconName::ChevronDown, COLLAPSE_FILE)
        };
        let selector = format!("diff-file-{path}");
        h_flex()
            .debug_selector({
                let selector = selector.clone();
                move || selector
            })
            .size_full()
            .pr_2()
            .gap_1()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_t_1()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                div()
                    .debug_selector({
                        let selector = format!("{selector}-fold");
                        move || selector
                    })
                    .child(
                        IconButton::new(("diff-file-fold", index), icon)
                            .icon_size(IconSize::XSmall)
                            .icon_color(Color::Muted)
                            .tooltip(Tooltip::text(tooltip))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.toggle_fold(index, cx);
                            })),
                    ),
            )
            .child(self.render_seen_checkbox(index, &selector, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(".ZedMono")
                    .text_size(px(12.))
                    .text_color(color(style::TEXT))
                    .child(shown),
            )
            .child(diff_stat(file.diff.counts, format!("{selector}-stat")))
            .child(
                div()
                    .debug_selector({
                        let selector = format!("{selector}-open");
                        move || selector
                    })
                    .child(
                        IconButton::new(("open-file", index), IconName::FileCode)
                            .icon_size(IconSize::XSmall)
                            .icon_color(Color::Muted)
                            .tooltip(|_, cx| Tooltip::for_action(OPEN_FILE, &OpenDiffFile, cx))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_file(index, None, cx);
                            })),
                    ),
            )
            .into_any_element()
    }

    /// The reference's `seen-checkbox`: "Mark File as Seen" / "Mark File as Unseen".
    fn render_seen_checkbox(&self, index: usize, selector: &str, cx: &Context<Self>) -> AnyElement {
        let file = &self.files[index];
        let seen = self
            .changes
            .read(cx)
            .is_seen(file.checkout, &file.diff.path);
        let tooltip = if seen {
            MARK_FILE_AS_UNSEEN
        } else {
            MARK_FILE_AS_SEEN
        };
        div()
            .debug_selector({
                let selector = format!("{selector}-seen{}", if seen { "-on" } else { "" });
                move || selector
            })
            .child(
                ui::Checkbox::new(("seen-checkbox", index), seen.into())
                    .tooltip(move |_, cx| Tooltip::for_action(tooltip, &ToggleDiffFileSeen, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_seen(index, cx);
                    })),
            )
            .into_any_element()
    }

    fn render_line(&self, file: usize, line: usize, cx: &Context<Self>) -> AnyElement {
        let diff_file = &self.files[file];
        let info = diff_file.lines[line];
        let text = diff_file
            .text(&info)
            .trim_end_matches(['\n', '\r'])
            .to_owned();
        let number = |at: Option<usize>| at.map(|at| (at + 1).to_string()).unwrap_or_default();
        // The theme's diff colors, as the reference's "Green/Red" default.
        let status = cx.theme().status();
        let (background, kind) = match info.kind {
            LineKind::Context => (None, "context"),
            LineKind::Added => (Some(status.created_background), "added"),
            LineKind::Deleted => (Some(status.deleted_background), "deleted"),
        };
        h_flex()
            .debug_selector(move || format!("diff-line-{file}-{line}-{kind}"))
            .size_full()
            .font_family(".ZedMono")
            .text_size(px(12.))
            .when_some(background, Styled::bg)
            .child(gutter(number(info.old)))
            .child(gutter(number(info.new)))
            .child(
                div()
                    .flex_none()
                    .pl_2()
                    .whitespace_nowrap()
                    .text_color(color(style::TEXT))
                    .child(text),
            )
            .into_any_element()
    }

    fn render_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let changes = self.changes.read(cx);
        let base = changes.base().clone();
        let tab = cx.entity().downgrade();
        h_flex()
            .debug_selector(|| "diff-bar".to_owned())
            .h(px(30.))
            .flex_none()
            .px_2()
            .gap_1()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .gap_1()
                    .min_w_0()
                    .child(base_selector(&base, changes.branch_label(), tab.clone()))
                    .when(matches!(base, DiffBase::Branch { .. }), |this| {
                        this.child(Self::branch_picker(&base, cx))
                    })
                    .when(changes.has_projects(), |this| {
                        this.child(project_filter(changes, tab))
                    }),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_none()
                    .when(!self.files.is_empty(), |this| {
                        let (seen, total) = changes.seen_progress();
                        let tooltip = seen_progress_tooltip(seen, total);
                        this.child(
                            div()
                                .id("diff-seen-progress")
                                .debug_selector(|| "diff-seen-progress".to_owned())
                                .tooltip(Tooltip::text(tooltip))
                                .child(
                                    Label::new(seen_progress_text(seen, total))
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                        )
                    })
                    .child(diff_stat(self.counts(), "pane-diff-stat".to_owned()))
                    .child(Self::display_options(cx)),
            )
    }

    /// "…", as the reference's `diff-display-options`.
    fn display_options(cx: &Context<Self>) -> impl IntoElement {
        let tab = cx.entity().downgrade();
        div()
            .debug_selector(|| "diff-display-options".to_owned())
            .child(
                PopoverMenu::new("diff-display-options")
                    .anchor(gpui::Anchor::TopRight)
                    .attach(gpui::Anchor::BottomRight)
                    .menu(move |window, cx| Some(display_options_menu(tab.clone(), window, cx)))
                    .trigger_with_tooltip(
                        IconButton::new("diff-display-options", IconName::Ellipsis)
                            .icon_size(IconSize::Small),
                        Tooltip::text(DISPLAY_OPTIONS),
                    ),
            )
    }

    fn branch_picker(_: &DiffBase, cx: &Context<Self>) -> impl IntoElement {
        let tab = cx.entity().downgrade();
        div()
            .debug_selector(|| "branch-base-picker".to_owned())
            .child(
                PopoverMenu::new("branch-base-picker")
                    .menu(move |window, cx| {
                        let tab = tab.upgrade()?;
                        branch_menu(&tab, window, cx)
                    })
                    .trigger_with_tooltip(
                        ButtonLike::new("branch-base-picker-trigger").child(
                            h_flex()
                                .gap_1()
                                .child(
                                    Icon::new(IconName::GitBranch)
                                        .size(IconSize::XSmall)
                                        .color(Color::Muted),
                                )
                                .child(
                                    Icon::new(IconName::ChevronDown)
                                        .size(IconSize::XSmall)
                                        .color(Color::Muted),
                                ),
                        ),
                        Tooltip::text(CHANGE_COMPARISON_BRANCH),
                    ),
            )
    }
}

fn gutter(number: String) -> impl IntoElement {
    div()
        .w(px(GUTTER_WIDTH))
        .flex_none()
        .pr_1()
        .text_right()
        .text_color(color(style::TEXT_TERTIARY))
        .child(number)
}

/// The hidden lines between excerpts, with "Expand Excerpt" up and down.
fn render_gap(
    row: usize,
    file: usize,
    hidden: usize,
    above: bool,
    below: bool,
    cx: &Context<DiffTab>,
) -> AnyElement {
    let button = |up: bool| {
        let (id, icon) = if up {
            ("expand-up", IconName::ArrowUp)
        } else {
            ("expand-down", IconName::ArrowDown)
        };
        div()
            .debug_selector(move || format!("{id}-{file}-{row}"))
            .child(
                IconButton::new((id, row), icon)
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(|_, cx| Tooltip::for_action(EXPAND_EXCERPT, &ExpandExcerpts, cx))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.expand(row, up, cx);
                    })),
            )
    };
    h_flex()
        .size_full()
        .gap_1()
        .bg(color(style::ELEMENT_BACKGROUND).opacity(0.4))
        .child(
            h_flex()
                .w(px(GUTTER_WIDTH * 2.))
                .justify_center()
                // Lines above the gap reveal downwards; lines below it, upwards.
                .when(below, |this| this.child(button(true)))
                .when(above, |this| this.child(button(false))),
        )
        .child(
            Label::new(format!("{hidden} hidden lines"))
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
}

fn split(side: &Side) -> Arc<[String]> {
    side.text().map_or_else(
        || Arc::from(Vec::<String>::new()),
        |text| text.split_inclusive('\n').map(str::to_owned).collect(),
    )
}

/// The base selector, as the reference's `diff-base-selector-trigger`.
fn base_selector(
    base: &DiffBase,
    branch: Option<String>,
    tab: WeakEntity<DiffTab>,
) -> impl IntoElement {
    let label = match base {
        DiffBase::Branch { .. } => format!("{SINCE} {}", branch.as_deref().unwrap_or(BRANCH)),
        DiffBase::LastCommit => format!("{SINCE} {LAST_COMMIT}"),
        DiffBase::LastTurn => format!("{SINCE} {LAST_TURN}"),
    };
    div()
        .debug_selector(|| "diff-base-selector-trigger".to_owned())
        .child(
            PopoverMenu::new("diff-base-selector")
                .menu(move |window, cx| Some(base_menu(tab.clone(), window, cx)))
                .trigger_with_tooltip(
                    ButtonLike::new("diff-base-selector-trigger").child(
                        h_flex()
                            .gap_1()
                            .child(
                                div()
                                    .debug_selector({
                                        let label = label.clone();
                                        move || format!("diff-base-label-{label}")
                                    })
                                    .child(Label::new(label).size(LabelSize::Small)),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            ),
                    ),
                    Tooltip::text(CHANGE_COMPARISON_BASE),
                ),
        )
}

/// The bases in the order of the selector's menu, as the reference's.
type BaseEntry = (&'static str, fn() -> DiffBase);

const BASES: [BaseEntry; 3] = [
    (BRANCH, DiffBase::default_branch),
    (LAST_COMMIT, || DiffBase::LastCommit),
    (LAST_TURN, || DiffBase::LastTurn),
];

/// The place of the base in [`BASES`].
const fn base_index(base: &DiffBase) -> usize {
    match base {
        DiffBase::Branch { .. } => 0,
        DiffBase::LastCommit => 1,
        DiffBase::LastTurn => 2,
    }
}

/// "Cycle Diff Base", as the reference's: Last Commit, then Branch, then Last Turn, then Last
/// Commit again (another order than the menu's).
pub const fn next_base(base: &DiffBase) -> DiffBase {
    match base {
        DiffBase::LastCommit => DiffBase::default_branch(),
        DiffBase::Branch { .. } => DiffBase::LastTurn,
        DiffBase::LastTurn => DiffBase::LastCommit,
    }
}

/// The base selector's menu: "Branch", "Last Commit" and "Last Turn", the current one checked.
pub fn base_menu(
    tab: WeakEntity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let current = tab
        .upgrade()
        .map_or(0, |tab| base_index(tab.read(cx).changes.read(cx).base()));
    ContextMenu::build(window, cx, move |menu, _, _| {
        BASES
            .iter()
            .enumerate()
            .fold(menu, |menu, (index, (label, base))| {
                let tab = tab.clone();
                let base = *base;
                menu.toggleable_entry(
                    *label,
                    index == current,
                    ui::IconPosition::End,
                    None,
                    move |_, cx| {
                        tab.update(cx, |tab, cx| tab.set_base(base(), cx)).ok();
                    },
                )
            })
    })
}

/// The branch picker's menu: the default branch, then the local branches.
fn branch_menu(
    tab: &Entity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Option<Entity<ContextMenu>> {
    let checkout = tab.read(cx).changes.read(cx).projects().first()?.checkout;
    tab.update(cx, |tab, _| tab.branches = Branches::Looking);
    let weak = tab.downgrade();
    let menu = ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
        let menu = menu.keep_open_on_confirm(false).header(YOUR_CHECKOUT);
        let Some(tab) = weak.upgrade() else {
            return menu;
        };
        let tab = tab.read(cx);
        let base = tab.changes.read(cx).base();
        let choose = |branch: String| {
            let weak = weak.clone();
            move |_: &mut Window, cx: &mut App| {
                weak.update(cx, |tab, cx| {
                    let base = tab
                        .changes
                        .read(cx)
                        .base()
                        .with_branch(checkout, branch.clone());
                    tab.set_base(base, cx);
                })
                .ok();
            }
        };
        match &tab.branches {
            Branches::Looking => menu.label(LOOKING_FOR_BRANCHES),
            Branches::Failed(error) => menu.label(format!("{COULD_NOT_LOAD_BRANCHES}{error}")),
            Branches::Found(found) => found.iter().fold(menu, |menu, name| {
                let on = base.branch_for(checkout) == Some(name.as_str());
                menu.toggleable_entry(
                    name.clone(),
                    on,
                    ui::IconPosition::End,
                    None,
                    choose(name.clone()),
                )
            }),
        }
    });
    tab.update(cx, |tab, cx| {
        tab.branch_popover = Some(menu.downgrade());
        tab.load_branches(checkout, menu.downgrade(), window, cx);
    });
    Some(menu)
}

/// The diff's "…" (Display Options): the labels say what the entry will do, as the reference's.
pub fn display_options_menu(
    tab: WeakEntity<DiffTab>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let (has_files, all_folded, all_seen, comments_shown) =
        tab.upgrade().map_or((false, false, false, true), |tab| {
            let tab = tab.read(cx);
            (
                !tab.files.is_empty(),
                tab.all_folded(),
                tab.all_seen(cx),
                tab.comments_shown(),
            )
        });
    ContextMenu::build(window, cx, move |menu, _, _| {
        let (folds, seen, comments) = (tab.clone(), tab.clone(), tab);
        // The file entries show only while the diff has files, as the reference's.
        let menu = if has_files {
            menu.entry(
                if all_folded {
                    EXPAND_ALL_FILES
                } else {
                    COLLAPSE_ALL_FILES
                },
                Some(Box::new(ToggleDiffFileFolds)),
                move |_, cx| {
                    folds.update(cx, DiffTab::toggle_all_folds).ok();
                },
            )
            .entry(
                if all_seen {
                    MARK_ALL_AS_UNSEEN
                } else {
                    MARK_ALL_AS_SEEN
                },
                Some(Box::new(ToggleDiffFilesSeen)),
                move |_, cx| {
                    seen.update(cx, DiffTab::toggle_all_seen).ok();
                },
            )
            .separator()
        } else {
            menu
        };
        menu.entry(
            if comments_shown {
                HIDE_COMMENTS
            } else {
                SHOW_COMMENTS
            },
            None,
            move |_, cx| {
                comments.update(cx, DiffTab::toggle_comments).ok();
            },
        )
    })
}

/// The project filter, as the reference's `diff-worktree-selector-trigger`.
fn project_filter(changes: &ThreadChanges, tab: WeakEntity<DiffTab>) -> impl IntoElement {
    // A filter on a project the thread no longer has, or whose folder is gone, shows as the
    // reference's "Unavailable Project".
    let label: SharedString = match changes.filter() {
        None => ALL_PROJECTS.into(),
        Some(only) => changes
            .diff()
            .and_then(|diff| {
                diff.projects
                    .iter()
                    .find(|project| project.checkout == only)
            })
            .filter(|project| project.root.is_dir())
            .map_or_else(
                || UNAVAILABLE_PROJECT.into(),
                |project| project.name.clone().into(),
            ),
    };
    div()
        .debug_selector(|| "diff-worktree-selector-trigger".to_owned())
        .child(
            PopoverMenu::new("diff-worktree-selector")
                .menu(move |window, cx| {
                    let changes = tab.upgrade()?.read(cx).changes.clone();
                    Some(project_menu(&changes, window, cx))
                })
                .trigger_with_tooltip(
                    ButtonLike::new("diff-worktree-selector-trigger").child(
                        h_flex()
                            .gap_1()
                            .child(Label::new(label).size(LabelSize::Small).color(Color::Muted))
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            ),
                    ),
                    Tooltip::text(FILTER_BY_PROJECT),
                ),
        )
}

/// The project filter's menu: "All Projects", then each project, the current one checked.
pub fn project_menu(
    changes: &Entity<ThreadChanges>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    let (projects, filter) = {
        let read = changes.read(cx);
        let projects: Vec<(CheckoutId, String)> = read
            .diff()
            .map(|diff| {
                diff.projects
                    .iter()
                    .map(|project| (project.checkout, project.name.clone()))
                    .collect()
            })
            .unwrap_or_default();
        (projects, read.filter())
    };
    let changes = changes.clone();
    ContextMenu::build(window, cx, move |menu, _, _| {
        let choose = |only: Option<CheckoutId>| {
            let changes = changes.clone();
            move |_: &mut Window, cx: &mut App| {
                changes.update(cx, |changes, cx| changes.set_filter(only, cx));
            }
        };
        let menu = menu.toggleable_entry(
            ALL_PROJECTS,
            filter.is_none(),
            ui::IconPosition::End,
            None,
            choose(None),
        );
        projects.into_iter().fold(menu, |menu, (checkout, name)| {
            menu.toggleable_entry(
                name,
                filter == Some(checkout),
                ui::IconPosition::End,
                None,
                choose(Some(checkout)),
            )
        })
    })
}

impl Render for DiffTab {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self
            .project_error(cx)
            .filter(|_| self.rows.is_empty())
            .or_else(|| self.state_text(cx));
        let detail = self
            .changes
            .read(cx)
            .only_error()
            .and_then(thread_changes::error_detail);
        let count = self.rows.len();
        let mut context = KeyContext::default();
        context.add(DIFF_VIEW_CONTEXT);
        if matches!(self.rows.get(self.cursor), Some(DiffRow::Header(file)) if self.folded.contains(&self.files[*file].key()))
        {
            context.add("FoldedCursor");
        }
        v_flex()
            .debug_selector(|| "diff-tab".to_owned())
            .key_context(context)
            .size_full()
            .on_action(
                cx.listener(|this, _: &zed_actions::editor::MoveDown, _, cx| {
                    this.move_by(true, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &zed_actions::editor::MoveUp, _, cx| {
                this.move_by(false, cx);
            }))
            .on_action(cx.listener(|this, _: &NextDiffFile, _, cx| this.go_to_file(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousDiffFile, _, cx| {
                this.go_to_file(false, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiffFileFold, _, cx| {
                this.toggle_cursor_fold(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiffFileFolds, _, cx| {
                this.toggle_all_folds(cx);
            }))
            .on_action(cx.listener(|this, _: &ExpandExcerpts, _, cx| this.expand_cursor(cx)))
            .on_action(cx.listener(|this, _: &OpenDiffFile, _, cx| {
                this.open_file_at_cursor(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiffFileSeen, _, cx| {
                this.toggle_cursor_seen(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleDiffFilesSeen, _, cx| {
                this.toggle_all_seen(cx);
            }))
            .on_action(cx.listener(|this, _: &CycleDiffBase, _, cx| this.cycle_base(cx)))
            .child(self.render_bar(cx))
            .child(
                div()
                    .id("diff-body")
                    .flex_1()
                    .min_h_0()
                    .track_focus(&self.focus)
                    .map(|this| match state {
                        Some(text) => this.child(
                            v_flex()
                                .debug_selector(move || format!("diff-state-{text}"))
                                .px_3()
                                .py_2()
                                .gap_1()
                                .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
                                .children(detail.map(|detail| {
                                    div()
                                        .debug_selector(|| "diff-state-detail".to_owned())
                                        .child(
                                            Label::new(detail)
                                                .size(LabelSize::XSmall)
                                                .color(Color::Muted),
                                        )
                                })),
                        ),
                        None => this.child(
                            uniform_list("diff-rows", count, cx.processor(Self::render_rows))
                                .with_horizontal_sizing_behavior(
                                    ListHorizontalSizingBehavior::Unconstrained,
                                )
                                .with_width_from_item(self.widest_row)
                                .track_scroll(&self.scroll)
                                .size_full(),
                        ),
                    }),
            )
    }
}
