//! The sidebar of the main window (images 2 and 3, L20).
//!
//! The "Projects" section lists the workspaces and their threads, child threads below their
//! parent, and the "Threads" section the threads without a project, each with its status. The
//! instance event channel updates it live; a reread of the database catches what other processes
//! did.
//!
//! The header of "Projects" has the filter and the "Add Project" button (#216,
//! `sidebar_add_project.rs`), and the header of "Threads" has the "New Thread" button, shown on
//! hover as the reference (`render_section_header` → `render_new_thread_button`). Its menu, "New
//! Thread in", lists the projects and "No Project" (#155, #156, `sidebar_new_thread.rs`), and the
//! row of a project has a + and a right click on it opens its menu, with "New Thread in…". The
//! thread is created empty and opened.
//!
//! A right click on a thread opens its context menu (#143, `sidebar_menu.rs`). The pinned threads
//! move to the "Pinned" section on top, with the threads below them, the unread ones to "Unread",
//! and the bookmarked ones are also listed under "Bookmarks", as the reference's sections.
//!
//! The threads are grouped, ordered and limited as `thread_list.*` says (#144, `thread_list.rs`),
//! from the filter menu of the first section's header. Dragging a thread onto a sibling moves it
//! there, and the order is kept in the runtime.
//!
//! The tags (#145, `sidebar_tags.rs`) show in each row and in the thread's menu, and the manager
//! opens from the menu and from the filter menu.
//!
//! The project's row shows "…" and + on hover (#160, `sidebar_projects.rs`): the menu marks or
//! archives the project's threads, renames it in the sidebar or removes it from there, and the
//! headers of Pinned and Archive have "…" with "Unpin All" and "Unarchive All".

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyView, ClickEvent, EventEmitter, MouseButton, Task, anchored, deferred};
use tokio::sync::broadcast::error::RecvError;
use trama_core::{MergeIndicator, ThreadId, ThreadStatus, WorkspaceId};
use trama_runtime::WaitingOn;
use ui::{ButtonLike, ContextMenu, PopoverMenu, PopoverMenuHandle, prelude::*};

use crate::account::{AccountProvider, initials_avatar};
use crate::attention::{self, WAITING_FOR_INPUT};
use crate::host::Host;
use crate::search_menu::SearchMenu;
use crate::sidebar_data::{SidebarData, ThreadRow};
use crate::sidebar_settings::{SidebarSettings, THREADS_GROUP};
use crate::style::{self, color};
use crate::thread_details::ThreadDetails;
use crate::thread_list::{self, GroupBy, PINNED_GROUP, Section, SectionKind};

#[path = "sidebar_add_project.rs"]
mod add_project;

#[path = "sidebar_filter.rs"]
mod filter;

#[path = "sidebar_menu.rs"]
mod context_menu;

#[path = "sidebar_new_thread.rs"]
mod new_thread;

#[path = "sidebar_tags.rs"]
mod tags;

#[path = "sidebar_projects.rs"]
mod projects;

#[path = "sidebar_subagents.rs"]
mod subagents;
pub use add_project::{
    ADD_PROJECT, CLONE_FAILED, CLONE_GIT_PROJECT, CLONE_GIT_PROJECT_TITLE, CLONING_PROJECT,
    COPY_GIT_ERROR, FETCHING_PROJECT, FINDING_PROJECTS, NO_PROJECTS_FOUND, OPEN_GIT_PROJECT,
    REPOSITORY_ADDRESS, SEARCH_PROJECTS,
};
pub use context_menu::{
    CHOOSING_TAG, CopyOption, DELETE_MESSAGE, DELETE_WITH_FOLDER_MESSAGE, Dialog, GENERATING_TITLE,
    MenuItem, SUBTHREAD_DELETE_MESSAGE, UNMERGED_DELETE_MESSAGE,
};
pub use filter::{FilterMenuItem, FilterSubmenu, NO_VISIBLE_PROJECTS};
pub use projects::{ALL_PROJECTS_REMOVED, ListActions};
pub use subagents::{QUEUED, STOPPED_BEFORE_RESULT};
pub use tags::{DELETE_TAG_MESSAGE, NO_TAGS};

/// How often the sidebar reads the database again, to see the turns of other processes. The
/// turns of this process come through the instance event channel right away.
pub const REREAD_INTERVAL: Duration = Duration::from_secs(1);

/// The height of a row, as measured on the reference.
const ROW_HEIGHT: f32 = 27.0;
/// Where a thread title starts, and how much each level of child threads indents it.
const THREAD_INDENT: f32 = 30.0;
const CHILD_INDENT: f32 = 16.0;
const EMPTY_SIDEBAR: &str = "empty";

/// How much narrower than the sidebar the account menu is, as the reference's.
const USER_MENU_MARGIN: f32 = 10.0;

/// What the person did in the sidebar that the window answers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarEvent {
    /// The person opened the thread.
    Selected(ThreadId),
    /// The open thread now works in a different checkout.
    CheckoutChanged(ThreadId),
    Fork(ThreadId),
    Review(ThreadId),
}

/// One row the sidebar shows, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// The header of a section, as "Projects", "Today" or "Pinned".
    Section {
        /// The group, as kept in `sidebar.collapsed`.
        group: String,
        label: String,
        kind: SectionKind,
        /// Whether its header has the filter menu: the first section of the grouping.
        global: bool,
        /// The color of the tag the section lists, in the grouping by tag (#145).
        color: Option<trama_core::TagColor>,
    },
    Project {
        id: WorkspaceId,
        /// The name shown: the one the person gave it in the sidebar, or its own (#160).
        name: String,
    },
    /// "All projects removed", below "Projects" once every project was removed (#160).
    ProjectsRemoved,
    Thread {
        row: ThreadRow,
        /// The list it is dragged within: a workspace's id or a section's group.
        block: String,
    },
    /// A bookmarked thread, listed again under "Bookmarks".
    Bookmark(ThreadRow),
    /// "Show more" below a list that the limit per project cut, or "Show less" once shown.
    More {
        group: String,
        hidden: usize,
        expanded: bool,
    },
    /// "Show more" below the children of a parent that the limit of children cut (L53), or "Show
    /// less" once shown.
    MoreChildren {
        parent: ThreadId,
        depth: usize,
        hidden: usize,
        expanded: bool,
    },
}

/// The menu open from a section's header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeaderMenu {
    /// The "New Thread" menu of the section (`projects` or `threads`).
    NewThread(&'static str),
    /// "Filter Threads" (#144), with its open submenu (#172).
    Filter(Option<FilterSubmenu>),
    /// The "…" of Pinned or Archive (#160).
    Actions(ListActions),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReloadState {
    Idle,
    Reading,
    Queued,
}

/// A thread the person drags to another place in its list.
#[derive(Debug, Clone)]
pub struct DraggedThread {
    pub thread: ThreadId,
    pub title: String,
}

impl Render for DraggedThread {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_0p5()
            .rounded_sm()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Label::new(self.title.clone()).size(LabelSize::Small))
    }
}

/// The sidebar and what it lists.
pub struct Sidebar {
    host: Arc<Host>,
    account: Arc<dyn AccountProvider>,
    data: SidebarData,
    loaded: bool,
    settings: SidebarSettings,
    /// The threads whose child threads are shown; the others keep them folded, as the reference.
    expanded: HashSet<ThreadId>,
    selected: Option<ThreadId>,
    /// A thread link can open an archived thread outside the Archive grouping.
    linked_selection: Option<ThreadId>,
    /// The section whose "New Thread" menu is open.
    header_menu: Option<HeaderMenu>,
    /// The lists whose threads beyond the limit per project are shown ("Show more").
    shown_all: HashSet<String>,
    /// The parents whose children beyond the limit of children are shown.
    shown_children: HashSet<ThreadId>,
    /// The thread opened from "Unread", which stays there until another is opened.
    kept_unread: Option<ThreadId>,
    thread_menu: Option<context_menu::ThreadMenu>,
    /// The account menu of the footer (#167).
    user_menu: PopoverMenuHandle<ContextMenu>,
    project_menu: Option<projects::ProjectMenu>,
    rename: Option<context_menu::Rename>,
    project_rename: Option<projects::ProjectRename>,
    /// The threads whose new title the model is writing ("Regenerate Title").
    regenerating: HashSet<ThreadId>,
    dialog: Option<Dialog>,
    details: Option<ThreadDetails>,
    tag_manager: Option<tags::TagManager>,
    /// The menu of the "Add Project" button of the header (#216).
    add_project_menu: PopoverMenuHandle<SearchMenu<add_project::AddProjectMenu>>,
    /// The modal of "Clone Git Project…" (#216).
    clone_project: Option<add_project::CloneProject>,
    /// The threads the model is tagging ("Auto-tag Thread").
    auto_tagging: HashSet<ThreadId>,
    saving_order: bool,
    order_revision: u64,
    today: jiff::civil::Date,
    /// The threads just created, to open once the sidebar lists them.
    opening: Vec<ThreadId>,
    reload_state: ReloadState,
    tasks: Vec<Task<()>>,
}

impl std::fmt::Debug for Sidebar {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Sidebar")
            .field("data", &self.data)
            .field("settings", &self.settings)
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    /// The sidebar of the host's instance: it reads the threads now, follows the instance event
    /// channel and rereads the database every [`REREAD_INTERVAL`].
    pub fn new(host: Arc<Host>, account: Arc<dyn AccountProvider>, cx: &mut Context<Self>) -> Self {
        let settings = SidebarSettings::load(host.runtime().instance().settings());
        let today = host.runtime().local_now().date();
        let mut this = Self {
            host,
            account,
            data: SidebarData::default(),
            loaded: false,
            settings,
            expanded: HashSet::new(),
            selected: None,
            linked_selection: None,
            header_menu: None,
            shown_all: HashSet::new(),
            shown_children: HashSet::new(),
            kept_unread: None,
            thread_menu: None,
            user_menu: PopoverMenuHandle::default(),
            project_menu: None,
            rename: None,
            project_rename: None,
            regenerating: HashSet::new(),
            dialog: None,
            details: None,
            tag_manager: None,
            add_project_menu: PopoverMenuHandle::default(),
            clone_project: None,
            auto_tagging: HashSet::new(),
            saving_order: false,
            order_revision: 0,
            today,
            opening: Vec::new(),
            reload_state: ReloadState::Idle,
            tasks: Vec::new(),
        };
        this.tasks = vec![this.follow_events(cx), Self::reread(cx)];
        this.reload(cx);
        this
    }

    /// What the sidebar lists.
    pub const fn data(&self) -> &SidebarData {
        &self.data
    }

    /// A thread available to open in the current grouping or explicitly selected by the Inbox.
    pub fn listed_thread(&self, thread: ThreadId) -> Option<&ThreadRow> {
        self.listed_thread_in(&self.data, thread)
    }

    fn listed_thread_in<'a>(
        &self,
        data: &'a SidebarData,
        thread: ThreadId,
    ) -> Option<&'a ThreadRow> {
        if self.settings.list.group_by == GroupBy::State || self.linked_selection == Some(thread) {
            data.any_thread(thread)
        } else {
            data.thread(thread)
        }
    }

    /// Whether the first read of the threads came back.
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// The sidebar's settings: the width and the folded groups.
    pub const fn settings(&self) -> &SidebarSettings {
        &self.settings
    }

    /// Whether the account menu of the footer is open (#167).
    pub fn user_menu_open(&self) -> bool {
        self.user_menu.is_deployed()
    }

    /// Whether the open account menu has the keyboard, so ⎋ closes it.
    pub fn user_menu_focused(&self, window: &Window, cx: &App) -> bool {
        self.user_menu.is_focused(window, cx)
    }

    /// Opens or closes the account menu of the footer, after this update.
    pub fn toggle_user_menu(&self, window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.user_menu.clone();
        window.defer(cx, move |window, cx| handle.toggle(window, cx));
    }

    /// The width the sidebar has now.
    pub const fn width(&self) -> f32 {
        self.settings.width
    }

    /// The open thread.
    pub const fn selected(&self) -> Option<ThreadId> {
        self.selected
    }

    /// Opens the thread. An unread thread stays in "Unread" until another one is opened.
    pub fn select(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        self.linked_selection = None;
        self.select_thread(thread, cx);
    }

    pub(crate) fn open_linked_thread(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        if self.data.any_thread(thread).is_some() {
            self.select_linked_thread(thread, cx);
        } else {
            self.linked_selection = Some(thread);
            self.reload(cx);
        }
    }

    fn select_linked_thread(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        self.linked_selection = self.data.thread(thread).is_none().then_some(thread);
        self.select_thread(thread, cx);
    }

    fn select_thread(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        let unread = self.kept_unread == Some(thread)
            || self
                .data
                .thread(thread)
                .is_some_and(|row| row.unread && !row.marks.pinned);
        self.kept_unread = unread.then_some(thread);
        // Opening reads it; the next read of the runtime says so too.
        if let Some(row) = self.data.thread_mut(thread) {
            row.unread = false;
        }
        self.selected = Some(thread);
        cx.emit(SidebarEvent::Selected(thread));
        cx.notify();
    }

    /// Opens the thread once the sidebar lists it, with its parents unfolded, as a fork just made
    /// (#142).
    pub fn open_when_listed(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        self.opening.push(thread);
        self.reload(cx);
    }

    /// Opens or closes the "New Thread" menu of the section (`projects` or `threads`).
    pub fn toggle_new_thread_menu(&mut self, group: &'static str, cx: &mut Context<Self>) {
        let menu = HeaderMenu::NewThread(group);
        self.header_menu = (self.header_menu != Some(menu)).then_some(menu);
        cx.notify();
    }

    /// Whether a "New Thread" menu is open.
    pub const fn new_thread_menu_open(&self) -> bool {
        matches!(self.header_menu, Some(HeaderMenu::NewThread(_)))
    }

    /// Folds or unfolds a group (`projects`, `threads` or a workspace id) and keeps the choice.
    pub fn toggle_group(&mut self, group: &str, cx: &mut Context<Self>) {
        self.settings.toggle(group);
        cx.notify();
    }

    /// Shows or hides the child threads of the thread.
    pub fn toggle_children(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
        if !self.expanded.remove(&thread) {
            self.expanded.insert(thread);
        }
        cx.notify();
    }

    /// Changes the width while the person drags the edge, without saving it.
    pub fn resize(&mut self, width: f32, cx: &mut Context<Self>) {
        self.settings.resize(width);
        cx.notify();
    }

    /// Keeps the width the person left the edge at.
    pub fn finish_resize(&self) {
        self.settings.save_width();
    }

    /// The sections of the sidebar as `thread_list.*` groups and orders them, now.
    pub fn sections(&self) -> Vec<Section> {
        thread_list::sections(
            &self.data,
            &self.settings.list,
            self.kept_unread,
            self.selected,
            &self.host.runtime().local_now(),
        )
    }

    /// The rows the sidebar shows, in order, with the folded groups, the children and the threads
    /// beyond the limit per project left out.
    pub fn rows(&self) -> Vec<Row> {
        let list = &self.settings.list;
        let mut rows = Vec::new();
        let sections = self.sections();
        let global = sections
            .iter()
            .position(|section| {
                !matches!(
                    section.kind,
                    SectionKind::Pinned | SectionKind::Unread | SectionKind::Bookmarks
                )
            })
            .unwrap_or(0);
        for (index, section) in sections.into_iter().enumerate() {
            rows.push(Row::Section {
                group: section.group.clone(),
                label: section.label.clone(),
                kind: section.kind,
                global: index == global,
                color: section.color,
            });
            if self.settings.is_collapsed(&section.group) {
                continue;
            }
            if section.removed {
                rows.push(Row::ProjectsRemoved);
            }
            // The Threads section, of the threads without a project, is not a project (L54).
            let limited =
                list.group_by == GroupBy::Project && section.kind == SectionKind::Projects;
            for block in section.blocks {
                if let Some((id, name)) = block.project {
                    let name = self.project_label(id, name);
                    rows.push(Row::Project { id, name });
                    if self.settings.is_collapsed(&block.group) {
                        continue;
                    }
                }
                if section.kind == SectionKind::Bookmarks {
                    rows.extend(block.threads.into_iter().map(|node| {
                        let mut row = node.row;
                        row.depth = 0;
                        row.has_children = false;
                        Row::Bookmark(row)
                    }));
                    continue;
                }
                let total = block.threads.len();
                let limit = list
                    .threads_per_project
                    .filter(|limit| limited && total > *limit);
                let expanded = self.shown_all.contains(&block.group);
                let shown = match limit {
                    Some(limit) if !expanded => &block.threads[..limit],
                    _ => &block.threads[..],
                };
                let mut flat = Vec::new();
                thread_list::flatten_limited(
                    shown,
                    list.subthreads_per_thread,
                    &self.shown_children,
                    &mut flat,
                );
                self.thread_rows(flat, &block.group, &mut rows);
                if let Some(limit) = limit {
                    rows.push(Row::More {
                        group: block.group,
                        hidden: total - limit,
                        expanded,
                    });
                }
            }
        }
        rows
    }

    /// Shows the threads of the list beyond the limit per project, or hides them again, without
    /// changing the setting.
    pub fn toggle_show_more(&mut self, group: &str, cx: &mut Context<Self>) {
        if !self.shown_all.remove(group) {
            self.shown_all.insert(group.to_owned());
        }
        cx.notify();
    }

    /// Shows the children of the parent beyond the limit of children, or hides them again,
    /// without changing the setting.
    pub fn toggle_more_children(&mut self, parent: ThreadId, cx: &mut Context<Self>) {
        if !self.shown_children.remove(&parent) {
            self.shown_children.insert(parent);
        }
        cx.notify();
    }

    /// Moves the dragged thread to the place of `target` in their list of siblings, and keeps the
    /// list's order in the runtime; the order becomes manual. A thread dragged onto another list
    /// stays where it was, as the reference.
    pub fn move_thread(
        &mut self,
        thread: ThreadId,
        target: ThreadId,
        block: &str,
        cx: &mut Context<Self>,
    ) {
        if thread == target || !self.can_reorder_in(block) {
            return;
        }
        let sort = self.settings.list.sort_by;
        let Some(order) = thread_list::move_thread(self.sections(), block, thread, target, sort)
        else {
            return;
        };
        self.saving_order = true;
        cx.notify();
        let runtime = self.host.runtime().clone();
        let saved = self.host.spawn(async move {
            runtime
                .set_thread_order([thread, target], order.ordinary, order.pinned)
                .await
        });
        cx.spawn(async move |this, cx| {
            let result = saved.await;
            this.update(cx, |this, cx| {
                this.saving_order = false;
                match result {
                    Ok(Ok(Some(order))) => {
                        this.order_revision += 1;
                        this.data.apply_order(&order);
                        if !order.ordinary.is_empty() && this.settings.list.sort_by == sort {
                            this.settings.select_manual_after_drag(sort);
                        }
                    }
                    Ok(Ok(None)) => {}
                    Ok(Err(error)) => {
                        tracing::warn!(%error, "the order of the threads could not be kept");
                    }
                    Err(error) => {
                        tracing::warn!(%error, "keeping the order of the threads stopped");
                    }
                }
                this.reload(cx);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn can_reorder_in(&self, block: &str) -> bool {
        !self.saving_order
            && (block == PINNED_GROUP || self.settings.list.group_by != GroupBy::Time)
    }

    /// The rows of a flattened list, without the children of a folded parent.
    fn thread_rows(&self, threads: Vec<thread_list::Flat>, block: &str, rows: &mut Vec<Row>) {
        let mut hidden: HashSet<ThreadId> = HashSet::new();
        let folded = |hidden: &HashSet<ThreadId>, parent: ThreadId| {
            hidden.contains(&parent) || !self.expanded.contains(&parent)
        };
        for entry in threads {
            match entry {
                thread_list::Flat::Thread(thread) => {
                    if let Some(parent) = thread.parent.filter(|_| thread.depth > 0)
                        && folded(&hidden, parent)
                    {
                        hidden.insert(thread.id);
                        continue;
                    }
                    rows.push(Row::Thread {
                        row: thread,
                        block: block.to_owned(),
                    });
                }
                thread_list::Flat::MoreChildren {
                    parent,
                    depth,
                    hidden: count,
                    expanded,
                } if !folded(&hidden, parent) => rows.push(Row::MoreChildren {
                    parent,
                    depth,
                    hidden: count,
                    expanded,
                }),
                thread_list::Flat::MoreChildren { .. } => {}
            }
        }
    }

    /// Reads the threads again. A read already under way reads once more when it ends.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reload_state != ReloadState::Idle {
            self.reload_state = ReloadState::Queued;
            return;
        }
        self.reload_state = ReloadState::Reading;
        let host = Arc::clone(&self.host);
        let mut order_revision = self.order_revision;
        cx.spawn(async move |this, cx| {
            loop {
                let runtime = host.runtime().clone();
                let read = host
                    .spawn(async move { SidebarData::load(&runtime).await })
                    .await;
                let again = this.update(cx, |this, cx| {
                    if order_revision == this.order_revision {
                        this.apply(read, cx);
                    }
                    order_revision = this.order_revision;
                    let again = this.reload_state == ReloadState::Queued;
                    this.reload_state = if again {
                        ReloadState::Reading
                    } else {
                        ReloadState::Idle
                    };
                    again
                });
                if !matches!(again, Ok(true)) {
                    break;
                }
            }
        })
        .detach();
    }

    fn apply(
        &mut self,
        read: Result<Result<SidebarData, trama_runtime::RuntimeError>, tokio::task::JoinError>,
        cx: &mut Context<Self>,
    ) {
        match read {
            Ok(Ok(data)) => {
                let today = self.host.runtime().local_now().date();
                let day_changed =
                    self.today != today && self.settings.list.group_by == GroupBy::Time;
                self.today = today;
                if data != self.data || !self.loaded || day_changed {
                    // A thread opened from "Archive" stays open; one that leaves the list goes.
                    let removed = self.selected.filter(|thread| {
                        self.listed_thread(*thread).is_some()
                            && self.listed_thread_in(&data, *thread).is_none()
                    });
                    let neighbor =
                        removed.and_then(|thread| self.unarchived_neighbor(thread, &data));
                    let checkout_changed = self.selected.filter(|&thread| {
                        self.listed_thread(thread)
                            .zip(self.listed_thread_in(&data, thread))
                            .is_some_and(|(old, new)| old.checkout_id != new.checkout_id)
                    });
                    if removed.is_some() {
                        self.selected = None;
                        if self.linked_selection == removed {
                            self.linked_selection = None;
                        }
                    }
                    self.data = data;
                    self.loaded = true;
                    if let Some(thread) = neighbor {
                        self.select(thread, cx);
                    }
                    if let Some(thread) = checkout_changed {
                        cx.emit(SidebarEvent::CheckoutChanged(thread));
                    }
                    cx.notify();
                }
                self.open_pending_threads(cx);
            }
            Ok(Err(error)) => tracing::warn!(%error, "the sidebar could not read the threads"),
            Err(error) => tracing::warn!(%error, "the sidebar's read of the threads stopped"),
        }
    }

    fn open_pending_threads(&mut self, cx: &mut Context<Self>) {
        for thread in std::mem::take(&mut self.opening) {
            let Some(row) = self.data.thread(thread) else {
                self.opening.push(thread);
                continue;
            };
            let mut parent = row.parent;
            while let Some(shown) = parent {
                self.expanded.insert(shown);
                parent = self.data.thread(shown).and_then(|row| row.parent);
            }
            self.select(thread, cx);
        }
        if let Some(thread) = self.linked_selection
            && self.selected != Some(thread)
            && self.data.any_thread(thread).is_some()
        {
            self.select_linked_thread(thread, cx);
        }
    }

    /// After the selected thread disappears, prefer the next surviving row, then the previous one.
    fn unarchived_neighbor(&self, thread: ThreadId, data: &SidebarData) -> Option<ThreadId> {
        let mut seen = HashSet::new();
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Thread { row, .. } | Row::Bookmark(row) if seen.insert(row.id) => Some(row.id),
                _ => None,
            })
            .collect();
        let index = rows.iter().position(|&id| id == thread)?;
        let remaining: HashSet<_> = data.all_threads().map(|row| row.id).collect();
        rows[index + 1..]
            .iter()
            .chain(rows[..index].iter().rev())
            .copied()
            .find(|id| remaining.contains(id))
    }

    /// Reads the threads again on every event of the instance; a reader that fell behind reads
    /// them again too.
    fn follow_events(&self, cx: &Context<Self>) -> Task<()> {
        let mut events = self.host.runtime().subscribe();
        cx.spawn(async move |this, cx| {
            loop {
                match events.recv().await {
                    Ok(_) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
                if this.update(cx, Self::reload).is_err() {
                    break;
                }
            }
        })
    }

    /// Reads the threads again every [`REREAD_INTERVAL`], for what other processes did.
    fn reread(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(REREAD_INTERVAL).await;
                if this.update(cx, Self::reload).is_err() {
                    break;
                }
            }
        })
    }

    fn render_row(
        &self,
        row: Row,
        first: bool,
        window_height: Pixels,
        cx: &Context<Self>,
    ) -> AnyElement {
        match row {
            Row::Section {
                group,
                label,
                kind,
                global,
                color,
            } => self.render_section(
                &group,
                (label, color),
                kind,
                global,
                (first, window_height),
                cx,
            ),
            Row::Project { id, name } => self.render_project(id, name, cx),
            Row::ProjectsRemoved => projects::render_projects_removed(),
            Row::Thread { row, block } => self.render_thread(row, "thread", Some(block), cx),
            Row::Bookmark(thread) => self.render_thread(thread, "bookmark-thread", None, cx),
            Row::More {
                group, expanded, ..
            } => Self::render_more(group, expanded, cx),
            Row::MoreChildren {
                parent,
                depth,
                expanded,
                ..
            } => Self::render_more_children(parent, depth, expanded, cx),
        }
    }

    fn render_section(
        &self,
        group: &str,
        (label, tag): (String, Option<trama_core::TagColor>),
        kind: SectionKind,
        global: bool,
        (first, window_height): (bool, Pixels),
        cx: &Context<Self>,
    ) -> AnyElement {
        // The header of Projects adds projects, as print 7: its new threads start in a project's
        // row, or from the Threads section.
        let creates = match kind {
            SectionKind::Projects => None,
            SectionKind::Threads => Some(THREADS_GROUP),
            _ if global => Some(THREADS_GROUP),
            _ => None,
        };
        let is_folded = self.settings.is_collapsed(group);
        let hover = format!("section-header-{group}");
        let folded = group.to_owned();
        h_flex()
            .id(SharedString::from(format!("section-{group}")))
            .debug_selector({
                let group = group.to_owned();
                move || format!("section-{group}")
            })
            .group(hover.clone())
            .h(px(ROW_HEIGHT))
            .when(!first, |this| this.mt(px(6.)))
            .pl(px(9.))
            .pr_1()
            .justify_between()
            .cursor_pointer()
            .child(
                h_flex()
                    .gap_1p5()
                    .when_some(tag, |this, tag| {
                        this.child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(color(style::tag_color(tag))),
                        )
                    })
                    .child(Label::new(label).color(Color::Muted))
                    .when(kind == SectionKind::Projects, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "section-projects-chevron".to_owned())
                                .child(
                                    Icon::new(if is_folded {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .when_some(ListActions::of(group), |this, actions| {
                        this.child(self.render_list_actions(actions, hover.clone(), cx))
                    })
                    .when(global, |this| {
                        this.child(self.render_filter_button(
                            Some(hover.clone()),
                            window_height,
                            cx,
                        ))
                        .child(self.render_add_project_button(Some(hover.clone()), cx))
                    })
                    .when_some(creates, |this, group| {
                        this.child(self.render_new_thread_button(
                            group,
                            Some(hover),
                            window_height * 0.75,
                            cx,
                        ))
                    }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_group(&folded, cx);
            }))
            .into_any_element()
    }

    /// "Show more" below a list cut by the limit per project, or "Show less" once shown.
    fn render_more(group: String, expanded: bool, cx: &Context<Self>) -> AnyElement {
        let selector = format!("more-threads-{group}");
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .h(px(ROW_HEIGHT))
            .pl(px(THREAD_INDENT))
            .cursor_pointer()
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .child(
                Label::new(if expanded { "Show less" } else { "Show more" })
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_show_more(&group, cx);
            }))
            .into_any_element()
    }

    /// "Show more" below the children the limit of children cut, at their depth
    /// (`more-child-threads`), or "Show less" once shown.
    fn render_more_children(
        parent: ThreadId,
        depth: usize,
        expanded: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let selector = format!("more-child-threads-{parent}");
        #[expect(
            clippy::cast_precision_loss,
            reason = "the depth of a thread is a handful of levels"
        )]
        let indent = (depth as f32).mul_add(CHILD_INDENT, THREAD_INDENT);
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .h(px(ROW_HEIGHT))
            .pl(px(indent))
            .cursor_pointer()
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .child(
                Label::new(if expanded { "Show less" } else { "Show more" })
                    .size(LabelSize::Small)
                    .color(Color::Muted),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_more_children(parent, cx);
            }))
            .into_any_element()
    }

    fn render_new_thread_button(
        &self,
        group: &'static str,
        hover: Option<String>,
        menu_height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let menu_open = self.header_menu == Some(HeaderMenu::NewThread(group));
        div()
            .relative()
            .child(
                div()
                    .debug_selector(move || format!("sidebar-new-thread-{group}"))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("sidebar-new-thread-{group}")),
                            IconName::Plus,
                        )
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .when_some(hover.filter(|_| !menu_open), |this, hover| {
                            this.visible_on_hover(hover)
                        })
                        .tooltip(ui::Tooltip::text("New Thread"))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                // Outside dismissal can run earlier during the same mouse-up.
                                this.header_menu =
                                    (!menu_open).then_some(HeaderMenu::NewThread(group));
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when(menu_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::TopRight)
                        .child(self.render_new_thread_menu(menu_height, cx)),
                ))
            })
    }

    fn render_thread(
        &self,
        thread: ThreadRow,
        prefix: &str,
        block: Option<String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = thread.id;
        let drag = block.filter(|block| self.can_reorder_in(block));
        let title = thread.title.clone();
        let listed = prefix == "thread";
        let selected = self.selected == Some(id) && listed;
        let expanded = self.expanded.contains(&id);
        #[expect(
            clippy::cast_precision_loss,
            reason = "the depth of a thread is a handful of levels"
        )]
        let indent = (thread.depth as f32).mul_add(CHILD_INDENT, THREAD_INDENT);
        let selector = format!("{prefix}-{id}");
        let subagent = listed && subagents::is_subagent(&thread);
        let indicator = subagents::indicator(&thread, subagent, attention_indicator(&thread));
        let marks = listed.then(|| marks(&thread));
        let tag_dots = self.render_row_tags(&thread);
        let tag_names = self.render_tag_names(&thread);
        let named = tag_names.is_some();
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .when(named, |this| this.min_h(px(ROW_HEIGHT)).py_0p5())
            .when(!named, |this| this.h(px(ROW_HEIGHT)))
            .w_full()
            .pl(px(indent))
            .pr_2()
            .gap_1()
            .cursor_pointer()
            .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
            .when(!selected, |this| {
                this.hover(|this| this.bg(color(style::ROW_HOVER)))
            })
            .when(thread.has_children, |this| {
                this.child(Self::render_children_toggle(id, indent, expanded, cx))
            })
            .children(
                subagent
                    .then(|| subagents::lead(&thread, indent))
                    .into_iter()
                    .flatten(),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_title(&thread, !listed))
                    .children(tag_names),
            )
            .children(tag_dots)
            .children(marks)
            .children(background_terminals(&thread))
            .children(indicator)
            .when(thread.unread && !selected, |this| {
                this.child(
                    div()
                        .debug_selector(move || format!("thread-status-unread-{id}"))
                        .flex_none()
                        .size(px(6.))
                        .rounded_full()
                        .bg(color(style::ACCENT)),
                )
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.open_thread_menu(id, event.position, !listed, cx);
                }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.select(id, cx);
            }))
            .when_some(drag, |this, block| {
                this.on_drag(DraggedThread { thread: id, title }, |dragged, _, _, cx| {
                    cx.new(|_| dragged.clone())
                })
                .drag_over::<DraggedThread>(|style, _, _, _| style.bg(color(style::ROW_HOVER)))
                .on_drop(cx.listener(
                    move |this, dragged: &DraggedThread, _, cx| {
                        this.move_thread(dragged.thread, id, &block, cx);
                    },
                ))
            })
            .into_any_element()
    }

    /// The chevron left of a parent's title, which shows or hides its children.
    fn render_children_toggle(
        id: ThreadId,
        indent: f32,
        expanded: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let chevron = format!("thread-children-{id}");
        div()
            .id(SharedString::from(chevron.clone()))
            .debug_selector(move || chevron)
            .absolute()
            .left(px(indent - 18.))
            .child(
                Icon::new(if expanded {
                    IconName::ChevronDown
                } else {
                    IconName::ChevronRight
                })
                .size(IconSize::XSmall)
                .color(Color::Muted),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.toggle_children(id, cx);
            }))
    }

    /// The thread's title, the editor while the person renames it, or "Generating title…".
    fn render_title(&self, thread: &ThreadRow, bookmark: bool) -> AnyElement {
        let id = thread.id;
        if let Some(rename) = self.rename.as_ref().filter(|rename| {
            rename.location == (context_menu::RenameLocation::Row { bookmark })
                && rename.thread == id
        }) {
            return div()
                .debug_selector(move || format!("thread-rename-{id}"))
                .key_context("ThreadRename")
                .flex_1()
                .min_w_0()
                .child(rename.editor.clone())
                .into_any_element();
        }
        if self.regenerating.contains(&id) {
            return div()
                .debug_selector(move || format!("thread-generating-title-{id}"))
                .flex_1()
                .min_w_0()
                .child(Label::new(GENERATING_TITLE).color(Color::Muted).truncate())
                .into_any_element();
        }
        div()
            .flex_1()
            .min_w_0()
            .child(Label::new(thread.title.clone()).truncate())
            .into_any_element()
    }

    /// The footer: the avatar and the name, which open the account menu (#167), and "Sign In".
    fn render_footer(&self) -> impl IntoElement {
        let name = self.account.display_name();
        let note = self.account.sign_in_note();
        let menu_width = px(self.width() - USER_MENU_MARGIN);
        let (account, host) = (Arc::clone(&self.account), Arc::clone(&self.host));
        // Marked while the menu is open, as the reference's.
        let trigger = ButtonLike::new("user-menu-trigger")
            .full_width()
            .tab_index(0_isize)
            .aria_label(format!("Account menu for {name}"))
            .aria_expanded(self.user_menu_open())
            .selected_style(ButtonStyle::Filled)
            .child(
                h_flex()
                    .w_full()
                    .gap_1p5()
                    .min_w_0()
                    .child(initials_avatar(&name, "footer-initials"))
                    .child(
                        div()
                            .debug_selector({
                                let name = name.clone();
                                move || format!("footer-name-{name}")
                            })
                            .min_w_0()
                            .child(Label::new(name).truncate()),
                    ),
            );
        h_flex()
            .h(px(36.))
            .flex_none()
            .px(px(5.))
            .gap_2()
            .justify_between()
            .border_t_1()
            .border_color(color(style::BORDER))
            .child(
                div().flex_1().min_w_0().child(
                    PopoverMenu::new("user-menu")
                        .full_width(true)
                        .anchor(gpui::Anchor::BottomLeft)
                        .attach(gpui::Anchor::TopLeft)
                        .offset(gpui::point(px(0.), px(-4.)))
                        .with_handle(self.user_menu.clone())
                        .menu(move |window, cx| {
                            Some(crate::user_menu::build(
                                &account, &host, menu_width, window, cx,
                            ))
                        })
                        .trigger(trigger),
                ),
            )
            .when(self.account.organization().is_none(), |this| {
                this.child(
                    div()
                        .id("sign-in")
                        .debug_selector(|| "sign-in".to_owned())
                        .child(
                            Button::new("sign-in-button", "Sign In")
                                .style(ButtonStyle::Outlined)
                                .size(ButtonSize::Compact)
                                .disabled(!self.account.can_sign_in()),
                        )
                        .when_some(note, |this, note| {
                            this.tooltip(move |_, cx| note_view(note.clone(), cx))
                        }),
                )
            })
    }
}

/// The marks of the row: the bookmark and the result of the last merge, with the reference's
/// tooltips.
fn marks(thread: &ThreadRow) -> AnyElement {
    let id = thread.id;
    h_flex()
        .flex_none()
        .gap_1()
        .when(thread.marks.bookmarked, |this| {
            this.child(
                div()
                    .debug_selector(move || format!("thread-bookmark-indicator-{id}"))
                    .child(
                        Icon::new(IconName::Bookmark)
                            .size(IconSize::XSmall)
                            .color(Color::Muted),
                    ),
            )
        })
        .when_some(thread.marks.merge, |this, merge| {
            let (name, icon, tint, tooltip) = match merge {
                MergeIndicator::Merged => {
                    ("merged", IconName::Check, Color::Success, "Merged Changes")
                }
                MergeIndicator::Failed => (
                    "failed",
                    IconName::XCircle,
                    Color::Error,
                    "Failed to Merge Changes",
                ),
            };
            this.child(
                div()
                    .id(SharedString::from(format!("land-result-{id}")))
                    .debug_selector(move || format!("thread-land-result-{id}-{name}"))
                    .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
                    .tooltip(ui::Tooltip::text(tooltip)),
            )
        })
        .into_any_element()
}

/// The thread's terminals in the background (#146), as the reference's
/// `thread-background-terminals-status`: the terminal icon, with "1 background terminal running"
/// on hover.
fn background_terminals(thread: &ThreadRow) -> Option<AnyElement> {
    let count = thread.background_terminals;
    if count == 0 {
        return None;
    }
    let id = thread.id;
    Some(
        h_flex()
            .id(SharedString::from(format!("background-terminals-{id}")))
            .debug_selector(move || format!("thread-background-terminals-status-{id}-{count}"))
            .flex_none()
            .gap_0p5()
            .child(
                Icon::new(IconName::Terminal)
                    .size(IconSize::XSmall)
                    .color(Color::Accent),
            )
            .when(count > 1, |this| {
                this.child(
                    Label::new(count.to_string())
                        .size(LabelSize::XSmall)
                        .color(Color::Muted),
                )
            })
            .tooltip(ui::Tooltip::text(crate::terminal::background_label(count)))
            .into_any_element(),
    )
}

/// What the row says at its end: that the turn waits for the person or for the usage limit, with
/// the time it resumes, or else the status.
fn attention_indicator(thread: &ThreadRow) -> Option<AnyElement> {
    let id = thread.id;
    match thread.waiting_on {
        Some(WaitingOn::Person) => Some(
            div()
                .id(SharedString::from(format!("waiting-{id}")))
                .debug_selector(move || format!("thread-waiting-for-input-{id}"))
                .flex_none()
                .child(
                    Label::new(WAITING_FOR_INPUT)
                        .size(LabelSize::XSmall)
                        .color(Color::Warning),
                )
                .into_any_element(),
        ),
        Some(WaitingOn::UsageLimit { resume_at }) => {
            let at = attention::time_of_day(resume_at);
            let selector = format!("thread-usage-limit-{id}-{at}");
            Some(
                h_flex()
                    .id(SharedString::from(format!("usage-limit-{id}")))
                    .debug_selector(move || selector)
                    .flex_none()
                    .gap_0p5()
                    .child(
                        Icon::new(IconName::Clock)
                            .size(IconSize::XSmall)
                            .color(Color::Warning),
                    )
                    .child(Label::new(at).size(LabelSize::XSmall).color(Color::Muted))
                    .tooltip(ui::Tooltip::text(attention::usage_limit_notice(resume_at)))
                    .into_any_element(),
            )
        }
        _ => status_indicator(id, thread.status),
    }
}

/// The indicator of a running or failed thread at the end of its row; an idle thread has none.
fn status_indicator(id: ThreadId, status: ThreadStatus) -> Option<AnyElement> {
    let (name, icon, tint) = match status {
        ThreadStatus::Running => ("running", IconName::LoadCircle, Color::Accent),
        ThreadStatus::Failed => ("failed", IconName::XCircle, Color::Error),
        ThreadStatus::Idle => return None,
    };
    Some(
        div()
            .debug_selector(move || format!("thread-status-{id}-{name}"))
            .flex_none()
            .child(Icon::new(icon).size(IconSize::XSmall).color(tint))
            .into_any_element(),
    )
}

/// The note on a disabled control, shown on hover.
struct Note(SharedString);

impl Render for Note {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .debug_selector(|| "sign-in-note".to_owned())
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Label::new(self.0.clone()).size(LabelSize::Small))
    }
}

fn note_view(note: String, cx: &mut App) -> AnyView {
    cx.new(|_| Note(note.into())).into()
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = self.rows();
        let overlay = self.render_overlay(window, cx);
        let window_height = window.viewport_size().height;
        v_flex()
            .size_full()
            .bg(color(style::SIDEBAR_BACKGROUND))
            .child(
                v_flex()
                    .id("sidebar-list")
                    .flex_1()
                    .min_h_0()
                    .pt_1()
                    .overflow_y_scroll()
                    .when(self.loaded && rows.is_empty(), |this| {
                        this.child(
                            h_flex()
                                .h(px(ROW_HEIGHT))
                                .pr_1()
                                .justify_end()
                                .child(self.render_filter_button(None, window_height, cx))
                                .child(self.render_add_project_button(None, cx))
                                .child(self.render_new_thread_button(
                                    EMPTY_SIDEBAR,
                                    None,
                                    window_height * 0.75,
                                    cx,
                                )),
                        )
                    })
                    .when(
                        self.loaded
                            && rows.is_empty()
                            && !self.settings.list.active_tags(&self.data).is_empty(),
                        |this| {
                            this.child(
                                div().px_2().child(
                                    Label::new("No threads with these tags")
                                        .size(LabelSize::Small)
                                        .color(Color::Muted),
                                ),
                            )
                        },
                    )
                    .children(
                        rows.into_iter().enumerate().map(|(index, row)| {
                            self.render_row(row, index == 0, window_height, cx)
                        }),
                    ),
            )
            .child(self.render_footer())
            .when_some(
                self.thread_menu
                    .filter(|menu| !self.header_menu_for(menu.thread)),
                |sidebar, menu| {
                    sidebar.child(deferred(
                        anchored()
                            .position(menu.position)
                            .child(self.render_thread_menu(menu, cx)),
                    ))
                },
            )
            .when_some(self.project_menu, |sidebar, menu| {
                sidebar.child(deferred(
                    anchored()
                        .position(menu.position)
                        .child(Self::render_project_menu(menu, cx)),
                ))
            })
            .children(overlay)
            .on_action(cx.listener(|this, _: &::menu::Confirm, _, cx| {
                if this.editing_tag() {
                    this.save_tag(cx);
                } else if this.renaming_project() {
                    this.confirm_project_rename(cx);
                } else {
                    this.confirm_rename(cx);
                }
            }))
            .on_action(cx.listener(|this, _: &::menu::Cancel, _, cx| {
                if this.editing_tag() {
                    this.back_to_tags(cx);
                } else if this.renaming_project() {
                    this.cancel_project_rename(cx);
                } else {
                    this.cancel_rename(cx);
                }
            }))
    }
}
