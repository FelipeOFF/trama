//! The context menu of a thread in the sidebar (L32, #143), with the items of the reference
//! (`build_thread_item_context_menu`) in the groups and order of its menu (#215, print 10 of
//! 28/11): "Share", grayed until the server's milestone (L137); "Fork Thread" and "Start Review";
//! "Rename" and "Regenerate Title"; "Pin", "Bookmark" and "Mark as Unread"; "View Details" and
//! "Copy Options" ›; "Tags", with the dots and the "Auto-tag Thread" button, "More Tags…" (which
//! holds "Manage Tags…", as the reference's tag picker), "Apply Tag to Subthreads" and "Show Tag
//! Names" (#145); and "Clear Merge Indicators", "Archive" and "Delete". A line parts two groups,
//! and an item with a shortcut shows it on the right. An archived thread has "View Details", "Copy
//! Options", "Unarchive" (L53) and "Delete".

use editor::Editor;
use gpui::{
    Action, ClickEvent, ClipboardItem, Entity, Focusable as _, Point, Stateful, Subscription,
};
use trama_core::ThreadId;
use trama_runtime::ChildKind;
use ui::prelude::*;

use super::{Sidebar, SidebarEvent};
use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};
use crate::thread_details::ThreadDetails;
use crate::thread_export;

/// What deleting a thread says, as the reference without the Cloud Runner, which Trama has not.
pub const DELETE_MESSAGE: &str = "Deletes the thread and its subthreads from this device.";
/// What deleting a thread without a project says: its folder goes with it (L45).
pub const DELETE_WITH_FOLDER_MESSAGE: &str = "Deletes the thread and its subthreads from this \
    device, with its folder and the files in it.";
/// Why a subthread is not deleted, as the reference.
pub const SUBTHREAD_DELETE_MESSAGE: &str = "Subthreads can only be archived. To delete one, \
    delete its top-level thread, which also deletes all of its subthreads.";
/// What deleting a thread with work that has not reached the original checkout says (K13), before
/// the list of what deleting it discards.
pub const UNMERGED_DELETE_MESSAGE: &str = "This thread has work that has not been merged into the \
    original checkout. Deleting it discards:";
/// The row's title while the model writes a new one, as the reference.
pub const GENERATING_TITLE: &str = "Generating title…";
/// "Auto-tag Thread" while the model chooses the tag, as the reference's `QuickTagMenu` (L57).
pub const CHOOSING_TAG: &str = "Choosing a tag…";

/// An item of the thread's context menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuItem {
    Rename,
    RegenerateTitle,
    CopyOptions,
    Pin,
    Bookmark,
    Unread,
    AutoTag,
    MoreTags,
    ManageTags,
    ApplyTagsToSubthreads,
    Fork,
    Review,
    ViewDetails,
    ClearMergeIndicators,
    Archive,
    Unarchive,
    Delete,
    /// "Share", grayed until the account and server milestone (L137).
    Share,
    /// "Show Tag Names", the setting `thread_list.show_tag_names`.
    ShowTagNames,
}

/// The group of the tags in the thread's menu, under the "Tags" heading.
const TAGS_GROUP: u8 = 5;

/// The debug selector of each item, in the order of [`MenuItem`].
const SELECTORS: [&str; 19] = [
    "thread-menu-rename",
    "thread-menu-regenerate-title",
    "thread-menu-copy-options",
    "thread-menu-pin",
    "thread-menu-bookmark",
    "thread-menu-unread",
    "thread-menu-auto-tag",
    "thread-menu-more-tags",
    "thread-menu-manage-tags",
    "thread-menu-apply-tags-to-subthreads",
    "sidebar-fork-thread",
    "sidebar-start-review",
    "thread-menu-view-details",
    "thread-menu-clear-merge-indicators",
    "thread-menu-archive",
    "thread-menu-unarchive",
    "thread-menu-delete",
    "thread-menu-share",
    "thread-menu-show-tag-names",
];

/// What "Copy Options" copies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CopyOption {
    Title,
    Content,
    Json,
}

impl CopyOption {
    const ALL: [Self; 3] = [Self::Title, Self::Content, Self::Json];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Title => "Thread Title",
            Self::Content => "Thread Content",
            Self::Json => "Thread Content as JSON",
        }
    }

    const fn selector(self) -> &'static str {
        match self {
            Self::Title => "thread-menu-copy-title",
            Self::Content => "thread-menu-copy-content",
            Self::Json => "thread-menu-copy-json",
        }
    }
}

impl MenuItem {
    /// The items of the thread's menu, in order, with their texts for the thread as it is now:
    /// "Pin" or "Unpin", "Bookmark" or "Remove Bookmark", "Mark as Unread" or "Mark as Read", and
    /// "Clear Merge Indicators" only when the thread has one.
    pub fn for_thread(row: &ThreadRow) -> Vec<(Self, &'static str)> {
        let mut items = vec![
            (Self::Share, "Share"),
            (Self::Fork, "Fork Thread"),
            (Self::Review, "Start Review"),
            (Self::Rename, "Rename"),
            (Self::RegenerateTitle, "Regenerate Title"),
            (Self::Pin, if row.marks.pinned { "Unpin" } else { "Pin" }),
            (
                Self::Bookmark,
                if row.marks.bookmarked {
                    "Remove Bookmark"
                } else {
                    "Bookmark"
                },
            ),
            (
                Self::Unread,
                if row.unread {
                    "Mark as Read"
                } else {
                    "Mark as Unread"
                },
            ),
            (Self::ViewDetails, "View Details"),
            (Self::CopyOptions, "Copy Options"),
            (Self::AutoTag, "Auto-tag Thread"),
            (Self::MoreTags, "More Tags…"),
            (Self::ShowTagNames, "Show Tag Names"),
        ];
        // As the reference's `can_start_review_or_land` (L48): not on a review, a merge thread or
        // a subagent's thread.
        if !matches!(row.kind, None | Some(ChildKind::Plain)) {
            items.retain(|(item, _)| *item != Self::Review);
        }
        // "An attached subagent cannot create a fork." (#169)
        if row.kind == Some(ChildKind::Subagent) {
            items.retain(|(item, _)| *item != Self::Fork);
        }
        if row.marks.merge.is_some() {
            items.push((Self::ClearMergeIndicators, "Clear Merge Indicators"));
        }
        items.push((Self::Archive, "Archive"));
        items.push((Self::Delete, "Delete"));
        items
    }

    /// The debug selector of the item, the same as its element id.
    pub const fn selector(self) -> &'static str {
        SELECTORS[self as usize]
    }

    /// The action of the item's shortcut, which its row shows on the right, as the reference's
    /// menu: ⇧⌘S, F2, ⌥⌘P, ⌘D, ⇧⌘U and ⌘W (#215).
    pub fn action(self) -> Option<Box<dyn Action>> {
        Some(match self {
            Self::Share => Box::new(crate::ShareThread),
            Self::Rename => Box::new(crate::RenameThread),
            Self::Pin => Box::new(crate::ToggleThreadPinned),
            Self::Bookmark => Box::new(crate::ToggleThreadBookmarked),
            Self::Unread => Box::new(crate::ToggleThreadUnread),
            Self::Archive => Box::new(crate::ArchiveThread),
            _ => return None,
        })
    }

    /// The group of the reference's menu the item is in, top to bottom.
    const fn group(self) -> u8 {
        match self {
            Self::Share => 0,
            Self::Fork | Self::Review => 1,
            Self::Rename | Self::RegenerateTitle => 2,
            Self::Pin | Self::Bookmark | Self::Unread => 3,
            Self::ViewDetails | Self::CopyOptions => 4,
            Self::AutoTag
            | Self::MoreTags
            | Self::ManageTags
            | Self::ApplyTagsToSubthreads
            | Self::ShowTagNames => TAGS_GROUP,
            Self::ClearMergeIndicators | Self::Archive | Self::Unarchive | Self::Delete => 6,
        }
    }

    const fn description(self) -> Option<&'static str> {
        match self {
            Self::Review => Some(crate::thread_view::START_REVIEW_DESCRIPTION),
            _ => None,
        }
    }
}

/// The open menu: the thread, where the person clicked and whether "Copy Options" is open.
#[derive(Debug, Clone, Copy)]
pub(super) struct ThreadMenu {
    pub thread: ThreadId,
    pub position: Point<Pixels>,
    pub copy_open: bool,
    /// Whether "More Tags…" is open (#145).
    pub tags_open: bool,
    pub bookmark: bool,
}

/// The title the person is typing in the row ("Rename").
pub(super) struct Rename {
    pub thread: ThreadId,
    pub bookmark: bool,
    pub editor: Entity<Editor>,
    _blur: Subscription,
}

/// A dialog over the window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// Asks before deleting the thread, with what goes with it; with a `seal`, the thread has
    /// unmerged work, and the confirmation discards only the work listed (K13, #161).
    Delete {
        thread: ThreadId,
        message: String,
        seal: Option<trama_runtime::UnmergedSeal>,
    },
    /// Tells the person why what they asked did not happen.
    Notice { title: String, message: String },
}

impl Sidebar {
    /// Opens the context menu of the thread where the person clicked.
    pub fn open_thread_menu(
        &mut self,
        thread: ThreadId,
        position: Point<Pixels>,
        bookmark: bool,
        cx: &mut Context<Self>,
    ) {
        self.header_menu = None;
        self.project_menu = None;
        self.settings.reload_favorite_tags();
        self.thread_menu = Some(ThreadMenu {
            thread,
            position,
            copy_open: false,
            tags_open: false,
            bookmark,
        });
        cx.notify();
    }

    /// The items of the open context menu, with their texts. "Apply Tag to Subthreads" shows
    /// only when a thread below this one misses one of its tags, as the reference.
    pub fn thread_menu_items(&self) -> Vec<(MenuItem, &'static str)> {
        self.thread_menu
            .and_then(|menu| self.listed_thread(menu.thread))
            .map(|row| {
                let mut items = MenuItem::for_thread(row);
                if self.auto_tagging.contains(&row.id) {
                    for (item, label) in &mut items {
                        if *item == MenuItem::AutoTag {
                            *label = CHOOSING_TAG;
                        }
                    }
                }
                if self.data.subthreads_miss_tags(row.id) {
                    let label = if row.tags.len() == 1 {
                        "Apply Tag to Subthreads"
                    } else {
                        "Apply Tags to Subthreads"
                    };
                    let at = items
                        .iter()
                        .position(|(item, _)| *item == MenuItem::MoreTags)
                        .map_or(items.len(), |at| at + 1);
                    items.insert(at, (MenuItem::ApplyTagsToSubthreads, label));
                }
                if self.data.thread(row.id).is_none() {
                    items.retain(|(item, _)| {
                        matches!(
                            item,
                            MenuItem::CopyOptions | MenuItem::ViewDetails | MenuItem::Delete
                        )
                    });
                    items.insert(items.len() - 1, (MenuItem::Unarchive, "Unarchive"));
                }
                items
            })
            .unwrap_or_default()
    }

    /// The dialog shown over the window, if one is.
    pub const fn dialog(&self) -> Option<&Dialog> {
        self.dialog.as_ref()
    }

    /// The details the "Thread Details" modal shows, once read.
    pub const fn details(&self) -> Option<&ThreadDetails> {
        self.details.as_ref()
    }

    /// The thread whose title the person is typing, if one.
    pub fn renaming(&self) -> Option<ThreadId> {
        self.rename.as_ref().map(|rename| rename.thread)
    }

    /// Does what the item of the thread's menu says.
    pub fn choose(
        &mut self,
        thread: ThreadId,
        item: MenuItem,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(row) = self.listed_thread(thread).cloned() else {
            return;
        };
        if self.choose_in_menu(thread, item, cx) {
            return;
        }
        let bookmark = self.thread_menu.take().is_some_and(|menu| menu.bookmark);
        cx.notify();
        match item {
            MenuItem::Rename => self.start_rename(&row, bookmark, window, cx),
            MenuItem::RegenerateTitle => self.regenerate_title(thread, cx),
            MenuItem::Fork => cx.emit(SidebarEvent::Fork(thread)),
            MenuItem::Review => cx.emit(SidebarEvent::Review(thread)),
            MenuItem::ViewDetails => self.view_details(thread, cx),
            MenuItem::Delete => self.ask_delete(&row, cx),
            MenuItem::ManageTags => self.open_tag_manager(cx),
            MenuItem::ApplyTagsToSubthreads => self.apply_tags_to_subthreads(thread, cx),
            MenuItem::ShowTagNames => self.toggle_show_tag_names(cx),
            _ => self.change(&row, item, cx),
        }
    }

    /// The items that leave the menu open: "Share", grayed until the server (L137), the
    /// submenus "Copy Options" and "More Tags…", and "Auto-tag Thread", which shows "Choosing a
    /// tag…" while the model chooses. Whether the item was one of them.
    fn choose_in_menu(&mut self, thread: ThreadId, item: MenuItem, cx: &mut Context<Self>) -> bool {
        match item {
            MenuItem::Share => {}
            MenuItem::CopyOptions | MenuItem::MoreTags => {
                if let Some(menu) = &mut self.thread_menu {
                    let copy = item == MenuItem::CopyOptions;
                    menu.copy_open = copy && !menu.copy_open;
                    menu.tags_open = !copy && !menu.tags_open;
                }
                cx.notify();
            }
            MenuItem::AutoTag => self.auto_tag(thread, cx),
            _ => return false,
        }
        true
    }

    /// Types the thread's title in its row, as "Rename" (F2, #215).
    pub fn rename_thread(&mut self, thread: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(row) = self.listed_thread(thread).cloned() {
            self.thread_menu = None;
            self.start_rename(&row, false, window, cx);
        }
    }

    /// Pins, bookmarks or marks the thread read or unread, as the item of its menu (⌥⌘P, ⌘D and
    /// ⇧⌘U, #215).
    pub fn toggle_thread_mark(&self, thread: ThreadId, item: MenuItem, cx: &Context<Self>) {
        if !matches!(item, MenuItem::Pin | MenuItem::Bookmark | MenuItem::Unread) {
            return;
        }
        if let Some(row) = self.data.any_thread(thread) {
            self.change(row, item, cx);
        }
    }

    /// The items that change the thread in the runtime: pin, bookmark, read state, the merge
    /// indicator and the archive.
    fn change(&self, row: &ThreadRow, item: MenuItem, cx: &Context<Self>) {
        let (runtime, thread, marks, unread) =
            (self.host.runtime().clone(), row.id, row.marks, row.unread);
        match item {
            MenuItem::Pin => self.run(
                async move { runtime.set_thread_pinned(thread, !marks.pinned).await },
                "Could not pin thread",
                cx,
            ),
            MenuItem::Bookmark => self.run(
                async move {
                    runtime
                        .set_thread_bookmarked(thread, !marks.bookmarked)
                        .await
                },
                "Could not bookmark thread",
                cx,
            ),
            MenuItem::Unread => self.run(
                async move {
                    if unread {
                        runtime.mark_thread_opened(thread).await
                    } else {
                        runtime.mark_thread_unread(thread).await
                    }
                },
                "Could not mark thread",
                cx,
            ),
            MenuItem::ClearMergeIndicators => self.run(
                async move { runtime.clear_merge_indicators(thread).await },
                "Could not clear merge indicators",
                cx,
            ),
            MenuItem::Archive => self.archive_thread(thread, cx),
            MenuItem::Unarchive => self.run_reporting(
                async move { runtime.unarchive_thread(thread).await },
                "Could not unarchive thread",
                |sidebar, notices, cx| {
                    if !notices.is_empty() {
                        sidebar.notice("Unarchive", notices.join("\n"), cx);
                    }
                },
                cx,
            ),
            _ => {}
        }
    }

    pub(crate) fn archive_thread(&self, thread: ThreadId, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        self.run_reporting(
            async move { runtime.archive_thread(thread).await },
            "Could not archive thread",
            |sidebar, warnings, cx| {
                if !warnings.is_empty() {
                    sidebar.notice("Archive", warnings.join("\n"), cx);
                }
            },
            cx,
        );
    }

    /// Runs a change of the thread on the runtime; a refusal shows in a notice with the title.
    pub(super) fn run(
        &self,
        change: impl Future<Output = Result<(), trama_runtime::RuntimeError>> + Send + 'static,
        failure: &'static str,
        cx: &Context<Self>,
    ) {
        self.run_reporting(change, failure, |_, (), _| {}, cx);
    }

    pub(super) fn run_reporting<T: Send + 'static>(
        &self,
        change: impl Future<Output = Result<T, trama_runtime::RuntimeError>> + Send + 'static,
        failure: &'static str,
        success: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) {
        let done = self.host.spawn(change);
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                match settled(result) {
                    Ok(value) => success(this, value, cx),
                    Err(error) => this.notice(failure, error, cx),
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn notice(&mut self, title: &str, message: String, cx: &mut Context<Self>) {
        self.dialog = Some(Dialog::Notice {
            title: title.to_owned(),
            message,
        });
        cx.notify();
    }

    /// Closes the dialog without doing anything.
    pub fn dismiss_dialog(&mut self, cx: &mut Context<Self>) {
        self.dialog = None;
        self.details = None;
        cx.notify();
    }

    fn ask_delete(&mut self, row: &ThreadRow, cx: &mut Context<Self>) {
        if row.parent.is_some() {
            self.notice("Delete", SUBTHREAD_DELETE_MESSAGE.to_owned(), cx);
            return;
        }
        let message = if row.without_project {
            DELETE_WITH_FOLDER_MESSAGE
        } else {
            DELETE_MESSAGE
        };
        self.dialog = Some(Dialog::Delete {
            thread: row.id,
            message: message.to_owned(),
            seal: None,
        });
        cx.notify();
    }

    /// Deletes the thread the dialog asked about. A thread with unmerged work is not deleted: the
    /// dialog comes back with what deleting it discards, and its confirmation discards only that
    /// work (K13). If the work changed since the list, the dialog comes back with the new list
    /// and nothing is deleted (#161).
    pub fn confirm_delete(&mut self, cx: &mut Context<Self>) {
        let Some(Dialog::Delete { thread, seal, .. }) = self.dialog.take() else {
            return;
        };
        cx.notify();
        let runtime = self.host.runtime().clone();
        let deleted = self.host.spawn(async move {
            match seal {
                Some(seal) => runtime.delete_thread_seen(thread, seal).await,
                None => runtime.delete_thread(thread).await,
            }
        });
        cx.spawn(async move |this, cx| {
            let result = deleted.await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(Err(trama_runtime::RuntimeError::UnmergedWork { lost, seal, .. })) => {
                        this.dialog = Some(Dialog::Delete {
                            thread,
                            message: if lost.is_empty() {
                                DELETE_MESSAGE.to_owned()
                            } else {
                                unmerged_message(&lost)
                            },
                            seal: (!lost.is_empty()).then_some(seal),
                        });
                        cx.notify();
                    }
                    result => {
                        if let Err(error) = settled(result) {
                            this.notice("Could not delete thread", error, cx);
                        }
                    }
                }
                this.reload(cx);
            })
            .ok();
        })
        .detach();
    }

    fn start_rename(
        &mut self,
        row: &ThreadRow,
        bookmark: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = row.title.clone();
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_text(title, window, cx);
            editor.select_all(&editor::actions::SelectAll, window, cx);
            editor
        });
        let focus = editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.cancel_rename(cx));
        self.rename = Some(Rename {
            thread: row.id,
            bookmark,
            editor,
            _blur: blur,
        });
        cx.notify();
    }

    /// Gives the thread the title typed in its row; a blank one leaves the title as it was.
    pub fn confirm_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.rename.take() else {
            return;
        };
        cx.notify();
        let title = rename.editor.read(cx).text(cx);
        if title.trim().is_empty() {
            return;
        }
        let (runtime, thread) = (self.host.runtime().clone(), rename.thread);
        self.run(
            async move { runtime.rename_thread(thread, title).await },
            "Could not rename thread",
            cx,
        );
    }

    /// Leaves the title as it was.
    pub fn cancel_rename(&mut self, cx: &mut Context<Self>) {
        if self.rename.take().is_some() {
            cx.notify();
        }
    }

    fn regenerate_title(&mut self, thread: ThreadId, cx: &Context<Self>) {
        if !self.regenerating.insert(thread) {
            return;
        }
        let runtime = self.host.runtime().clone();
        let done = self
            .host
            .spawn(async move { runtime.regenerate_thread_title(thread).await });
        cx.spawn(async move |this, cx| {
            let result = done.await;
            this.update(cx, |this, cx| {
                this.regenerating.remove(&thread);
                if let Err(error) = settled(result) {
                    this.notice("Could not regenerate the title", error, cx);
                }
                this.reload(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Copies the thread's title, content or JSON to the clipboard.
    pub fn copy(&mut self, thread: ThreadId, option: CopyOption, cx: &mut Context<Self>) {
        self.thread_menu = None;
        cx.notify();
        if option == CopyOption::Title {
            if let Some(row) = self.listed_thread(thread) {
                cx.write_to_clipboard(ClipboardItem::new_string(row.title.clone()));
            }
            return;
        }
        let runtime = self.host.runtime().clone();
        let read = self
            .host
            .spawn(async move { runtime.transcript(thread).await });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| match settled(read) {
                Ok(transcript) => {
                    let text = if option == CopyOption::Json {
                        thread_export::content_json(&transcript)
                    } else {
                        thread_export::content_markdown(&transcript)
                    };
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
                Err(error) => this.notice("Could not copy thread", error, cx),
            })
            .ok();
        })
        .detach();
    }

    fn view_details(&self, thread: ThreadId, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let read = self
            .host
            .spawn(async move { ThreadDetails::load(&runtime, thread).await });
        cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match settled(read) {
                    Ok(details) => this.details = Some(details),
                    Err(error) => this.notice("Could not read thread details", error, cx),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_thread_menu(&self, menu: ThreadMenu, cx: &Context<Self>) -> AnyElement {
        let thread = menu.thread;
        let items = self.thread_menu_items();
        // A subagent's row has the reference's own menu (#169).
        let id = if self
            .listed_thread(thread)
            .is_some_and(|row| row.kind == Some(ChildKind::Subagent))
        {
            "attached-subagent-context-menu"
        } else {
            "sidebar-thread-menu"
        };
        let auto_tag = items
            .iter()
            .find(|(item, _)| *item == MenuItem::AutoTag)
            .map(|(_, label)| *label);
        let mut rows = Vec::new();
        let mut group = None;
        for (item, label) in items {
            if group != Some(item.group()) {
                if group.is_some() {
                    rows.push(separator(item.group()));
                }
                if item.group() == TAGS_GROUP {
                    rows.push(tags_heading());
                    rows.push(self.render_quick_tags(thread, auto_tag, cx));
                }
                group = Some(item.group());
            }
            // "Auto-tag Thread" is the button at the end of the dots.
            if item != MenuItem::AutoTag {
                rows.push(self.render_menu_item(thread, item, label, cx));
            }
        }
        let main = panel(id).children(rows);
        h_flex()
            .id("sidebar-thread-menus")
            .items_start()
            .gap_1()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.thread_menu = None;
                cx.notify();
            }))
            .child(main)
            .when(menu.tags_open, |this| {
                this.child(self.render_tags_submenu(thread, cx))
            })
            .when(menu.copy_open, |this| {
                this.child(
                    panel("thread-menu-copy-submenu").children(CopyOption::ALL.map(|option| {
                        menu_row(option.selector(), option.label(), None).on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.copy(thread, option, cx);
                            },
                        ))
                    })),
                )
            })
            .into_any_element()
    }

    /// A row of the thread's menu, with its shortcut on the right.
    fn render_menu_item(
        &self,
        thread: ThreadId,
        item: MenuItem,
        label: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let shortcut = item.action().map(|action| {
            div()
                .debug_selector(move || format!("{}-shortcut", item.selector()))
                .flex_none()
                .child(ui::KeyBinding::for_action(action.as_ref(), cx).size(px(11.)))
        });
        if item == MenuItem::Share {
            return disabled_row(item.selector(), label)
                .children(shortcut)
                .into_any_element();
        }
        let checked = item == MenuItem::ShowTagNames && self.settings.list.show_tag_names;
        // As print 10, the description shows on hover, not under the item.
        menu_row(item.selector(), label, None)
            .when_some(item.description(), |row, description| {
                row.tooltip(ui::Tooltip::text(description))
            })
            .children(shortcut)
            .when(item == MenuItem::CopyOptions, |row| {
                row.child(
                    Icon::new(IconName::ChevronRight)
                        .size(IconSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .when(checked, |row| {
                row.child(
                    div()
                        .debug_selector(|| "thread-menu-show-tag-names-check".to_owned())
                        .child(
                            Icon::new(IconName::Check)
                                .size(IconSize::XSmall)
                                .color(Color::Accent),
                        ),
                )
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                this.choose(thread, item, window, cx);
            }))
            .into_any_element()
    }

    /// The dialog or the details modal over the window, centered on it.
    pub(super) fn render_overlay(&self, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let body = if let Some(manager) = &self.tag_manager {
            self.render_tag_manager(manager, cx)
        } else if let Some(details) = &self.details {
            render_details(details, cx)
        } else {
            render_dialog(self.dialog.as_ref()?, cx)
        };
        let size = window.viewport_size();
        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(size.width / 2., size.height / 5.))
                    .anchor(gpui::Anchor::TopCenter)
                    .child(body),
            )
            .with_priority(1)
            .into_any_element(),
        )
    }
}

/// The outcome of work run on the runtime's tokio threads, with its error as text.
/// What deleting the thread discards, after [`UNMERGED_DELETE_MESSAGE`].
fn unmerged_message(lost: &[String]) -> String {
    let mut message = UNMERGED_DELETE_MESSAGE.to_owned();
    for item in lost {
        message.push_str("\n- ");
        message.push_str(item);
    }
    message
}

pub(super) fn settled<T>(
    result: Result<Result<T, trama_runtime::RuntimeError>, tokio::task::JoinError>,
) -> Result<T, String> {
    result
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

pub(super) fn panel(id: &'static str) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .p_1()
        .min_w(px(200.))
        .rounded_md()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER_VARIANT))
}

pub(super) fn menu_row(
    id: &'static str,
    label: &'static str,
    description: Option<&'static str>,
) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .px_2()
        .py_0p5()
        .gap_2()
        .justify_between()
        .rounded_sm()
        .cursor_pointer()
        .hover(|row| row.bg(color(style::ROW_HOVER)))
        .child(
            v_flex()
                .child(Label::new(label).size(LabelSize::Small))
                .when_some(description, |row, description| {
                    row.child(
                        Label::new(description)
                            .size(LabelSize::XSmall)
                            .color(Color::Muted),
                    )
                }),
        )
}

/// A grayed row of a menu, which does nothing when clicked.
fn disabled_row(id: &'static str, label: &'static str) -> Stateful<Div> {
    h_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .px_2()
        .py_0p5()
        .gap_2()
        .justify_between()
        .rounded_sm()
        .child(
            div()
                .debug_selector(move || format!("{id}-disabled"))
                .child(
                    Label::new(label)
                        .size(LabelSize::Small)
                        .color(Color::Disabled),
                ),
        )
        .on_click(|_, _, cx| cx.stop_propagation())
}

/// The line between two groups of the thread's menu, before the group.
fn separator(group: u8) -> AnyElement {
    div()
        .debug_selector(move || format!("thread-menu-separator-{group}"))
        .my_1()
        .h(px(1.))
        .bg(color(style::BORDER_VARIANT))
        .into_any_element()
}

/// "Tags", over the dots of the thread's menu.
fn tags_heading() -> AnyElement {
    div()
        .debug_selector(|| "thread-menu-tags-header".to_owned())
        .px_2()
        .pt_0p5()
        .child(
            Label::new("Tags")
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
        .into_any_element()
}

pub(super) fn modal(id: &'static str, width: f32) -> Stateful<Div> {
    v_flex()
        .id(id)
        .debug_selector(move || id.to_owned())
        .occlude()
        .w(px(width))
        .p_3()
        .gap_2()
        .rounded_lg()
        .bg(color(style::ELEMENT_BACKGROUND))
        .border_1()
        .border_color(color(style::BORDER_VARIANT))
        .shadow_lg()
}

fn render_dialog(dialog: &Dialog, cx: &Context<Sidebar>) -> AnyElement {
    let (title, message, confirm, discard) = match dialog {
        Dialog::Delete { message, seal, .. } => ("Delete", message.as_str(), true, seal.is_some()),
        Dialog::Notice { title, message } => (title.as_str(), message.as_str(), false, false),
    };
    let (delete_id, delete_label) = if discard {
        ("dialog-discard-and-delete", "Discard and Delete")
    } else {
        ("dialog-delete", "Delete")
    };
    let id = if confirm {
        "thread-delete-confirmation"
    } else {
        "thread-notice"
    };
    modal(id, 360.)
        .child(Label::new(title.to_owned()))
        .child(
            Label::new(message.to_owned())
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .child(
            h_flex()
                .mt_1()
                .gap_2()
                .justify_end()
                .child(
                    div().debug_selector(|| "dialog-cancel".to_owned()).child(
                        Button::new("dialog-cancel", if confirm { "Cancel" } else { "OK" })
                            .style(ButtonStyle::Subtle)
                            .on_click(cx.listener(|this, _, _, cx| this.dismiss_dialog(cx))),
                    ),
                )
                .when(confirm, |this| {
                    this.child(
                        div().debug_selector(move || delete_id.to_owned()).child(
                            Button::new(delete_id, delete_label)
                                .style(ButtonStyle::Tinted(ui::TintColor::Error))
                                .on_click(cx.listener(|this, _, _, cx| this.confirm_delete(cx))),
                        ),
                    )
                }),
        )
        .into_any_element()
}

fn render_details(details: &ThreadDetails, cx: &Context<Sidebar>) -> AnyElement {
    modal("thread-details-modal", 440.)
        .child(
            h_flex()
                .justify_between()
                .child(Label::new("Thread Details"))
                .child(
                    div()
                        .debug_selector(|| "close-thread-details".to_owned())
                        .child(
                            IconButton::new("close-thread-details", IconName::Close)
                                .icon_size(IconSize::Small)
                                .on_click(cx.listener(|this, _, _, cx| this.dismiss_dialog(cx))),
                        ),
                ),
        )
        .child(
            v_flex()
                .id("thread-details-content")
                .max_h(px(640.))
                .overflow_y_scroll()
                .gap_2()
                .children(details.sections.iter().map(|section| {
                    v_flex()
                        .gap_0p5()
                        .child(
                            Label::new(section.heading)
                                .size(LabelSize::XSmall)
                                .color(Color::Muted),
                        )
                        .children(section.rows.iter().map(|(label, value)| {
                            h_flex()
                                .gap_3()
                                .justify_between()
                                .child(
                                    Label::new(*label)
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                )
                                .child(div().min_w_0().child(
                                    Label::new(value.clone()).size(LabelSize::Small).truncate(),
                                ))
                        }))
                })),
        )
        .into_any_element()
}
