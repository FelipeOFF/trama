//! The actions of the Project panel's entries (#203), as the reference's project panel: New File
//! and New Folder, named in a field inside the tree; Rename (F2), named in the row; Delete, after
//! the confirmation; Copy Path, Copy Relative Path, Reveal in Finder and Open in Default App;
//! Fold and Unfold Directory and Collapse All; and the context menu with them.
//!
//! A name is checked when the person confirms it, with the reference's errors under the field;
//! typing hides the error. The field goes away when the focus leaves it, as the reference's.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use editor::{Editor, EditorEvent};
use gpui::{ClipboardItem, Entity, Focusable as _, PromptLevel, Subscription};
use ui::{ContextMenu, ContextMenuEntry, DocumentationSide, prelude::*};

use super::{OpenFile, ProjectPanel, ProjectPanelEvent};
use crate::file_document::PausedDocuments;
use crate::project_entry::{self, Checkout, EntryError, EntryKind};
use crate::project_tree::RowKind;
use crate::{
    CollapseAllEntries, CopyPath, CopyRelativePath, DeleteEntry, FoldDirectory, NewDirectory,
    NewFile, OpenWithSystem, RenameEntry, RevealInFileManager, UnfoldDirectory,
};

pub const NEW_FILE: &str = "New File";
pub const NEW_FOLDER: &str = "New Folder";
pub const OPEN_IN_DEFAULT_APP: &str = "Open in Default App";
pub const REVEAL_IN_FINDER: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else {
    "Reveal in File Manager"
};
pub const COPY_PATH: &str = "Copy Path";
pub const COPY_RELATIVE_PATH: &str = "Copy Relative Path";
pub const UNFOLD_DIRECTORY: &str = "Unfold Directory";
pub const FOLD_DIRECTORY: &str = "Fold Directory";
pub const COLLAPSE_ALL: &str = "Collapse All";
pub const RENAME: &str = "Rename";
pub const DELETE: &str = "Delete";
pub const CANCEL: &str = "Cancel";
/// The detail of the delete confirmation, as the reference's.
pub const CANNOT_BE_UNDONE: &str = "This cannot be undone.";

/// The question of the delete confirmation, as the reference's.
pub fn delete_question(name: &str) -> String {
    format!("Are you sure you want to permanently delete {name}?")
}

/// Why an entry of the menu is off, in the reference's words for the change it would make.
pub fn read_only_reason(change: &str) -> String {
    format!("This folder is read-only, so you can't {change}.")
}

/// The host and the thread whose workspace reserves the panel's changes.
type ThreadHost = (Arc<crate::Host>, trama_core::ThreadId);

/// What the field names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Editing {
    /// A new entry in the folder.
    New { parent: PathBuf, kind: EntryKind },
    /// The entry at the path, renamed.
    Rename { path: PathBuf },
}

/// The field inside the tree, with the error of the last confirmation.
pub struct EditState {
    pub(super) target: Editing,
    pub(super) editor: Entity<Editor>,
    pub(super) error: Option<SharedString>,
    /// While the disk change runs: the field stays, and a confirmation waits.
    processing: bool,
    _events: [Subscription; 2],
}

/// An entry of the menu: a label and its action, off with a reason, or a separator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuItem {
    Entry {
        label: &'static str,
        reason: Option<String>,
    },
    Separator,
}

impl ProjectPanel {
    /// The field, while the person names an entry.
    pub fn editing(&self) -> Option<&Editing> {
        self.edit.as_ref().map(|edit| &edit.target)
    }

    /// The error under the field, after a confirmation the reference refuses.
    pub fn edit_error(&self) -> Option<&str> {
        self.edit.as_ref()?.error.as_deref()
    }

    /// Where the panel changes the disk, and the thread whose workspace reserves the edits.
    fn checkout(&self, cx: &App) -> Option<(PathBuf, Option<ThreadHost>)> {
        let root = self.root()?.to_path_buf();
        let thread = self.store.as_ref().map(|store| {
            let store = store.read(cx);
            (Arc::clone(store.host()), store.thread())
        });
        Some((root, thread))
    }

    /// Runs the change on the disk away from the window, under the workspace's reservation.
    fn run_change<T, F>(
        &self,
        cx: &App,
        change: F,
    ) -> Option<impl Future<Output = Result<T, EntryError>> + use<T, F>>
    where
        T: Send + 'static,
        F: FnOnce(&Checkout) -> Result<T, EntryError> + Send + 'static,
    {
        let (root, thread) = self.checkout(cx)?;
        let (host, thread) = thread?;
        Some(async move {
            let runtime = host.runtime().clone();
            host.spawn(async move {
                let workspace = runtime
                    .thread_workspace_root(thread)
                    .await
                    .map_err(|_| EntryError::WorktreeUnavailable)?;
                let checkout = Checkout { root, workspace };
                tokio::task::spawn_blocking(move || change(&checkout))
                    .await
                    .map_err(|_| EntryError::WorktreeUnavailable)?
            })
            .await
            .map_err(|_| EntryError::WorktreeUnavailable)?
        })
    }

    /// The folder the entry's changes write: the entry's for a folder, the one holding it for a
    /// file.
    fn folder_of(&self, index: usize) -> PathBuf {
        match self.rows().get(index) {
            Some(row) if row.kind.is_dir() => row.path.clone(),
            Some(row) => row.path.parent().map(Path::to_path_buf).unwrap_or_default(),
            None => PathBuf::new(),
        }
    }

    fn can_change(&self, folder: &Path) -> bool {
        self.root().is_some_and(|root| {
            Checkout {
                root: root.to_path_buf(),
                workspace: None,
            }
            .can_change(folder)
        })
    }

    /// New File and New Folder: the field opens at the top of the selected folder's children, or
    /// of the folder holding the selected file, with the folder open.
    pub fn start_new(&mut self, kind: EntryKind, window: &mut Window, cx: &mut Context<Self>) {
        let parent = self
            .selected_index()
            .map_or_else(PathBuf::new, |index| self.folder_of(index));
        if self.root().is_none() || !self.can_change(&parent) {
            return;
        }
        if let Some(tree) = &mut self.tree {
            let mut folder = Some(parent.as_path());
            while let Some(dir) = folder {
                tree.view.expanded.insert(dir.to_path_buf());
                folder = dir.parent();
            }
            tree.view.expanded.insert(PathBuf::new());
            tree.rebuild_rows();
        }
        self.read_disk(cx);
        self.start_edit(Editing::New { parent, kind }, "", window, cx);
    }

    /// Rename (F2), of a file or a folder (L165): the field selects the entire name.
    pub fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = &self.rows()[index];
        if matches!(row.kind, RowKind::Root { .. }) || !self.can_change_entry(index) {
            return;
        }
        let path = row.path.clone();
        // A folded row renames its last folder, by that folder's own name.
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        self.start_edit(Editing::Rename { path }, &name, window, cx);
        if let Some(edit) = &self.edit {
            edit.editor.update(cx, |editor, cx| {
                editor.change_selections(
                    editor::SelectionEffects::default(),
                    window,
                    cx,
                    |selections| {
                        selections.select_ranges([
                            editor::MultiBufferOffset(0)..editor::MultiBufferOffset(name.len())
                        ]);
                    },
                );
            });
        }
    }

    /// Renaming or deleting needs write access to the containing folder and must respect a
    /// read-only folder selected in the tree.
    fn can_change_entry(&self, index: usize) -> bool {
        let row = &self.rows()[index];
        !trama_tools::path::in_version_control(&row.path)
            && self.can_change(row.path.parent().unwrap_or_else(|| Path::new("")))
            && (!row.kind.is_dir() || self.can_change(&row.path))
    }

    fn start_edit(
        &mut self,
        target: Editing,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_text(text, window, cx);
            editor
        });
        let edited = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited)
                && let Some(edit) = &mut this.edit
                && edit.error.take().is_some()
            {
                cx.notify();
            }
        });
        // The field goes when the focus leaves it, as the reference's; a window that loses the
        // focus keeps the field and its focus.
        let blurred = cx.on_blur(&editor.focus_handle(cx), window, |this, _, cx| {
            if this.edit.as_ref().is_some_and(|edit| !edit.processing) {
                this.edit = None;
                cx.notify();
            }
        });
        window.focus(&editor.focus_handle(cx), cx);
        self.edit = Some(EditState {
            target,
            editor,
            error: None,
            processing: false,
            _events: [edited, blurred],
        });
        if let Some(index) = self.edit_slot() {
            self.scroll
                .scroll_to_item(index, gpui::ScrollStrategy::Center);
        }
        cx.notify();
    }

    /// ↩ in the field: the name is checked and the change goes to the disk; a refused name shows
    /// its error and the field stays.
    pub(super) fn confirm_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(edit) = &self.edit else { return };
        if edit.processing {
            return;
        }
        let text = edit.editor.read(cx).text(cx);
        match edit.target.clone() {
            Editing::New { parent, kind } => self.confirm_new(&parent, kind, &text, window, cx),
            Editing::Rename { path } => self.confirm_rename(&path, &text, window, cx),
        }
    }

    fn confirm_new(
        &mut self,
        parent: &Path,
        kind: EntryKind,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some((name, kind)) = project_entry::typed_entry(text, kind) else {
            self.cancel_edit(window, cx);
            return;
        };
        let Some(root) = self.root().map(Path::to_path_buf) else {
            return;
        };
        let path = match project_entry::new_entry_path(&root, parent, &name) {
            Ok(path) => path,
            Err(error) => return self.refuse(&error, cx),
        };
        let created = path.clone();
        let change = self.run_change(cx, move |checkout| checkout.create(&created, kind));
        self.finish_change(
            change,
            PausedDocuments::default(),
            window,
            cx,
            move |this, active, _, cx| {
                if active {
                    this.reveal_created(&path, cx);
                    if kind == EntryKind::File {
                        cx.emit(ProjectPanelEvent::Open(OpenFile { root, path }));
                    }
                }
            },
        );
    }

    fn confirm_rename(
        &mut self,
        from: &Path,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.root().map(Path::to_path_buf) else {
            return;
        };
        let to = match project_entry::renamed_path(&root, from, text) {
            Ok(to) if to == from => return self.cancel_edit(window, cx),
            Ok(to) => to,
            Err(error) => return self.refuse(&error, cx),
        };
        let (source, target) = (from.to_path_buf(), to.clone());
        let change = self.run_change(cx, move |checkout| checkout.rename(&source, &target));
        let from = from.to_path_buf();
        let paused = PausedDocuments::under(&root, &from, cx);
        self.finish_change(
            change,
            paused,
            window,
            cx,
            move |this, active, paused, cx| {
                paused.rename(&from, &to, cx);
                if active {
                    this.moved(&from, &to);
                    this.reveal_created(&to, cx);
                }
                cx.emit(ProjectPanelEvent::Renamed { root, from, to });
            },
        );
    }

    /// Waits for the change; once it is on the disk, the field goes and `done` follows; a refusal
    /// shows under the field.
    fn finish_change(
        &mut self,
        change: Option<impl Future<Output = Result<(), EntryError>> + 'static>,
        mut paused: PausedDocuments,
        window: &Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, bool, &PausedDocuments, &mut Context<Self>) + 'static,
    ) {
        let (Some(change), Some(edit)) = (change, &mut self.edit) else {
            paused.resume(cx);
            return self.refuse(&EntryError::WorktreeUnavailable, cx);
        };
        edit.processing = true;
        let field = edit.editor.clone();
        let store = self.store.clone();
        cx.spawn_in(window, async move |this, cx| {
            paused.wait().await;
            let result = change.await;
            this.update_in(cx, |this, window, cx| {
                let active = this.store == store
                    && this.edit.as_ref().is_some_and(|edit| edit.editor == field);
                if active && let Some(edit) = &mut this.edit {
                    edit.processing = false;
                }
                match result {
                    Ok(()) => {
                        if active {
                            this.edit = None;
                            if field.focus_handle(cx).is_focused(window) {
                                window.focus(&this.focus, cx);
                            }
                        }
                        done(this, active, &paused, cx);
                        this.read_disk(cx);
                    }
                    Err(error) if active => this.refuse(&error, cx),
                    Err(_) => {}
                }
                cx.notify();
            })
            .ok();
            gpui::AsyncApp::update(cx, |cx| paused.resume(cx));
        })
        .detach();
    }

    fn refuse(&mut self, error: &EntryError, cx: &mut Context<Self>) {
        if let Some(edit) = &mut self.edit {
            edit.error = Some(error.to_string().into());
            cx.notify();
        }
    }

    /// ⎋ in the field: it goes, and the focus goes back to the tree.
    pub(super) fn cancel_edit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.edit.take().is_some() {
            window.focus(&self.focus, cx);
            cx.notify();
        }
    }

    /// Selects the entry just made or renamed, with the folders above it open.
    fn reveal_created(&mut self, path: &Path, cx: &mut Context<Self>) {
        if let Some(tree) = &mut self.tree {
            let mut folder = path.parent();
            while let Some(dir) = folder {
                tree.view.expanded.insert(dir.to_path_buf());
                folder = dir.parent();
            }
            tree.rebuild_rows();
        }
        self.selected = Some(path.to_path_buf());
        cx.notify();
    }

    /// The open folders and the selection follow a rename.
    fn moved(&mut self, from: &Path, to: &Path) {
        let follow = |path: &PathBuf| {
            path.strip_prefix(from)
                .map_or_else(|_| path.clone(), |rest| to.join(rest))
        };
        if let Some(tree) = &mut self.tree {
            tree.view.expanded = tree.view.expanded.iter().map(follow).collect();
            tree.view.unfolded = tree.view.unfolded.iter().map(follow).collect();
        }
        self.selected = self.selected.as_ref().map(follow);
    }

    /// Delete: the reference's confirmation, then the entry goes for good, and the selection
    /// moves to the next entry beside it, the one before, or the folder above.
    pub fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows()[index].clone();
        if matches!(row.kind, RowKind::Root { .. }) || !self.can_change_entry(index) {
            return;
        }
        let path = row.path;
        let Some(root) = self.root().map(Path::to_path_buf) else {
            return;
        };
        let store = self.store.clone();
        let delete = path.clone();
        let Some(change) = self.run_change(cx, move |checkout| checkout.delete(&delete)) else {
            return;
        };
        let name = path
            .file_name()
            .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
        let answer = window.prompt(
            PromptLevel::Warning,
            &delete_question(&name),
            Some(CANNOT_BE_UNDONE),
            &[DELETE, CANCEL],
            cx,
        );
        let after = self.selection_after_removing(index);
        cx.spawn_in(window, async move |this, cx| {
            if answer.await != Ok(0) {
                return;
            }
            let mut paused =
                gpui::AsyncApp::update(cx, |cx| PausedDocuments::under(&root, &path, cx));
            paused.wait().await;
            let result = change.await;
            this.update_in(cx, |this, window, cx| match result {
                Ok(()) => {
                    if this.store == store && this.root() == Some(&root) {
                        if this.selected.as_ref() == Some(&path) {
                            this.selected = after;
                            window.focus(&this.focus, cx);
                        }
                        this.read_disk(cx);
                        cx.notify();
                    }
                    cx.emit(ProjectPanelEvent::Deleted { root, path });
                }
                Err(error) => {
                    tracing::warn!(%error, path = %path.display(), "the entry was not deleted");
                }
            })
            .ok();
            gpui::AsyncApp::update(cx, |cx| paused.resume(cx));
        })
        .detach();
    }

    /// The next entry beside the one at the index, the one before, or the folder above.
    fn selection_after_removing(&self, index: usize) -> Option<PathBuf> {
        let rows = self.rows();
        let depth = rows[index].depth;
        let next = rows[index + 1..]
            .iter()
            .take_while(|row| row.depth >= depth)
            .find(|row| row.depth == depth);
        let previous = rows[..index]
            .iter()
            .rev()
            .take_while(|row| row.depth >= depth)
            .find(|row| row.depth == depth);
        let parent = rows[..index].iter().rev().find(|row| row.depth < depth);
        next.or(previous).or(parent).map(|row| row.path.clone())
    }

    /// The absolute path of the selected entry.
    fn selected_absolute(&self) -> Option<PathBuf> {
        Some(self.root()?.join(self.selected.as_ref()?))
    }

    /// Copy Path: the entry's absolute path.
    pub fn copy_path(&self, cx: &mut App) {
        if let Some(path) = self.selected_absolute() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                path.to_string_lossy().into_owned(),
            ));
        }
    }

    /// Copy Relative Path: the entry's path in the checkout, without the checkout's name; the
    /// checkout's name for the root.
    pub fn copy_relative_path(&self, cx: &mut App) {
        let (Some(tree), Some(selected)) = (&self.tree, &self.selected) else {
            return;
        };
        let text = if selected.as_os_str().is_empty() {
            tree.name.clone()
        } else {
            selected.to_string_lossy().into_owned()
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
    }

    /// Reveal in Finder: the window asks the system.
    pub fn reveal_in_file_manager(&self, cx: &mut Context<Self>) {
        if let Some(path) = self.selected_absolute() {
            cx.emit(ProjectPanelEvent::RevealInFileManager(path));
        }
    }

    /// Open in Default App: the system's app for the entry.
    pub fn open_with_system(&self, cx: &App) {
        let Some(path) = self.selected_absolute() else {
            return;
        };
        if let Ok(url) = url::Url::from_file_path(&path) {
            cx.open_url(url.as_str());
        } else {
            tracing::warn!(path = %path.display(), "the entry has no URL");
        }
    }

    /// Collapse All closes the folders below the root and keeps their fold settings.
    pub fn collapse_all(&mut self, cx: &mut Context<Self>) {
        let Some(tree) = &mut self.tree else { return };
        tree.view
            .expanded
            .retain(|path| path.as_os_str().is_empty());
        tree.rebuild_rows();
        self.read_disk(cx);
        cx.notify();
    }

    /// Unfold Directory: each folder of the selected folded row shows in its own row.
    pub fn unfold_directory(&mut self, cx: &mut Context<Self>) {
        let Some(index) = self.selected_index() else {
            return;
        };
        let row = self.rows()[index].clone();
        if !matches!(row.kind, RowKind::Dir { .. }) {
            return;
        }
        let Some(tree) = &mut self.tree else { return };
        let first = row.fold_start.as_deref().unwrap_or(&row.path);
        for folder in row
            .path
            .ancestors()
            .take_while(|path| path.starts_with(first))
        {
            tree.view.unfolded.insert(folder.to_path_buf());
            tree.view.expanded.insert(folder.to_path_buf());
        }
        tree.rebuild_rows();
        self.read_disk(cx);
        cx.notify();
    }

    /// Fold Directory: the selected folder folds with its single child folder in one row again.
    pub fn fold_directory(&mut self, cx: &mut Context<Self>) {
        let Some(selected) = self.selected.clone() else {
            return;
        };
        let Some(tree) = &mut self.tree else { return };
        tree.view.unfolded.remove(&selected);
        tree.view.expanded.remove(&selected);
        tree.rebuild_rows();
        if self.selected_index().is_none() {
            self.selected = self
                .rows()
                .iter()
                .find(|row| row.fold_start.as_deref() == Some(selected.as_path()))
                .map(|row| row.path.clone());
        }
        self.read_disk(cx);
        cx.notify();
    }

    /// The menu of the entry at the index, as the reference's installed app: its entries in
    /// order, with the ones off and why.
    pub fn menu_items(&self, index: usize) -> Vec<MenuItem> {
        let Some(row) = self.rows().get(index) else {
            return Vec::new();
        };
        let entry = |label, reason| MenuItem::Entry { label, reason };
        let off = |writable: bool, change: &str| (!writable).then(|| read_only_reason(change));
        let creates = self.can_change(&self.folder_of(index));
        let mut items = vec![
            entry(NEW_FILE, off(creates, "create files")),
            entry(NEW_FOLDER, off(creates, "create folders")),
            MenuItem::Separator,
            entry(OPEN_IN_DEFAULT_APP, None),
            entry(REVEAL_IN_FINDER, None),
            MenuItem::Separator,
            entry(COPY_PATH, None),
            entry(COPY_RELATIVE_PATH, None),
            MenuItem::Separator,
        ];
        if matches!(row.kind, RowKind::Dir { .. }) {
            items.push(entry(UNFOLD_DIRECTORY, None));
            items.push(entry(FOLD_DIRECTORY, None));
        }
        items.push(entry(COLLAPSE_ALL, None));
        if !matches!(row.kind, RowKind::Root { .. }) {
            let writable = self.can_change_entry(index);
            items.push(MenuItem::Separator);
            let (rename, change) = if row.kind.is_dir() {
                ("rename folders", "delete folders")
            } else {
                ("rename files", "delete files")
            };
            items.push(entry(RENAME, off(writable, rename)));
            items.push(entry(DELETE, off(writable, change)));
        }
        items
    }
}

/// The action of an entry of the menu.
fn menu_action(label: &str) -> Box<dyn gpui::Action> {
    match label {
        NEW_FILE => Box::new(NewFile),
        NEW_FOLDER => Box::new(NewDirectory),
        OPEN_IN_DEFAULT_APP => Box::new(OpenWithSystem),
        REVEAL_IN_FINDER => Box::new(RevealInFileManager),
        COPY_PATH => Box::new(CopyPath),
        COPY_RELATIVE_PATH => Box::new(CopyRelativePath),
        UNFOLD_DIRECTORY => Box::new(UnfoldDirectory),
        FOLD_DIRECTORY => Box::new(FoldDirectory),
        COLLAPSE_ALL => Box::new(CollapseAllEntries),
        RENAME => Box::new(RenameEntry),
        _ => Box::new(DeleteEntry),
    }
}

/// The menu of the entry at the index, which the right click opens: the entry is selected, and
/// each entry of the menu runs its action on it in the tree.
pub fn entry_context_menu(
    panel: &Entity<ProjectPanel>,
    index: usize,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    panel.update(cx, |panel, cx| panel.build_menu(index, window, cx))
}

impl ProjectPanel {
    fn build_menu(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Entity<ContextMenu> {
        self.select_index(index, cx);
        menu_of(self.menu_items(index), self.focus.clone(), window, cx)
    }

    /// The right click on a row: the entry's menu opens at the pointer.
    pub fn deploy_context_menu(
        &mut self,
        index: usize,
        position: gpui::Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = self.build_menu(index, window, cx);
        let dismissed = cx.subscribe_in(&menu, window, |this, _, _: &gpui::DismissEvent, _, cx| {
            this.context_menu = None;
            cx.notify();
        });
        window.focus(&menu.focus_handle(cx), cx);
        self.context_menu = Some((menu, position, dismissed));
        cx.notify();
    }

    /// The menu the right click opened, while it shows.
    pub fn context_menu(&self) -> Option<&Entity<ContextMenu>> {
        self.context_menu.as_ref().map(|(menu, _, _)| menu)
    }
}

fn menu_of(
    items: Vec<MenuItem>,
    focus: gpui::FocusHandle,
    window: &mut Window,
    cx: &mut App,
) -> Entity<ContextMenu> {
    ContextMenu::build(window, cx, move |menu, _, _| {
        items
            .into_iter()
            .fold(menu.context(focus), |menu, item| match item {
                MenuItem::Separator => menu.separator(),
                MenuItem::Entry {
                    label,
                    reason: None,
                } => menu.action(label, menu_action(label)),
                MenuItem::Entry {
                    label,
                    reason: Some(reason),
                } => menu.item(
                    ContextMenuEntry::new(label)
                        .action(menu_action(label))
                        .disabled(true)
                        .documentation_aside(DocumentationSide::Right, move |_| {
                            Label::new(reason.clone()).into_any_element()
                        }),
                ),
            })
    })
}
