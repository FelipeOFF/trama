//! The sidebar of the main window (images 2 and 3, L20).
//!
//! The "Projects" section lists the workspaces and their threads, child threads below their
//! parent, and the "Threads" section the threads without a project, each with its status. The
//! instance event channel updates it live; a reread of the database catches what other processes
//! did.
//!
//! The header of each section has the "New Thread" button, shown on hover as the reference
//! (`render_section_header` → `render_new_thread_button`). Its menu, "New Thread in", creates a
//! thread without a project with "No Project" (#155) and opens it.
//!
//! A right click on a thread opens its context menu (#143, `sidebar_menu.rs`). The pinned threads
//! move to the "Pinned" section on top, with the threads below them, and the bookmarked ones are
//! also listed under "Bookmarks", as the reference's sections.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use gpui::{AnyView, ClickEvent, EventEmitter, MouseButton, Task, anchored, deferred};
use tokio::sync::broadcast::error::RecvError;
use trama_core::{MergeIndicator, ThreadId, ThreadStatus, WorkspaceId};
use trama_runtime::WaitingOn;
use ui::prelude::*;

use crate::account::{AccountProvider, initials};
use crate::attention::{self, WAITING_FOR_INPUT};
use crate::host::Host;
use crate::sidebar_data::{Project, SidebarData, ThreadRow};
use crate::sidebar_settings::{
    BOOKMARKS_GROUP, PINNED_GROUP, PROJECTS_GROUP, SidebarSettings, THREADS_GROUP,
};
use crate::style::{self, color};
use crate::thread_details::ThreadDetails;

#[path = "sidebar_menu.rs"]
mod context_menu;
pub use context_menu::{
    CopyOption, DELETE_MESSAGE, DELETE_WITH_FOLDER_MESSAGE, Dialog, GENERATING_TITLE, MenuItem,
    SUBTHREAD_DELETE_MESSAGE,
};

/// How often the sidebar reads the database again, to see the turns of other processes. The
/// turns of this process come through the instance event channel right away.
pub const REREAD_INTERVAL: Duration = Duration::from_secs(1);

/// The height of a row, as measured on the reference.
const ROW_HEIGHT: f32 = 27.0;
/// Where a thread title starts, and how much each level of child threads indents it.
const THREAD_INDENT: f32 = 30.0;
const CHILD_INDENT: f32 = 16.0;
const EMPTY_SIDEBAR: &str = "empty";

/// What the person did in the sidebar that the window answers to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarEvent {
    /// The person opened the thread.
    Selected(ThreadId),
    Fork(ThreadId),
    Review(ThreadId),
}

/// One row the sidebar shows, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// The header of a section: "Projects" or "Threads".
    Section(&'static str),
    Project {
        id: WorkspaceId,
        name: String,
    },
    Thread(ThreadRow),
    /// A bookmarked thread, listed again under "Bookmarks".
    Bookmark(ThreadRow),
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
    /// The section whose "New Thread" menu is open.
    new_thread_menu: Option<&'static str>,
    thread_menu: Option<context_menu::ThreadMenu>,
    rename: Option<context_menu::Rename>,
    /// The threads whose new title the model is writing ("Regenerate Title").
    regenerating: HashSet<ThreadId>,
    dialog: Option<Dialog>,
    details: Option<ThreadDetails>,
    /// The threads just created, to open once the sidebar lists them.
    opening: Vec<ThreadId>,
    reloading: bool,
    reload_again: bool,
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
        let mut this = Self {
            host,
            account,
            data: SidebarData::default(),
            loaded: false,
            settings,
            expanded: HashSet::new(),
            selected: None,
            new_thread_menu: None,
            thread_menu: None,
            rename: None,
            regenerating: HashSet::new(),
            dialog: None,
            details: None,
            opening: Vec::new(),
            reloading: false,
            reload_again: false,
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

    /// Whether the first read of the threads came back.
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// The sidebar's settings: the width and the folded groups.
    pub const fn settings(&self) -> &SidebarSettings {
        &self.settings
    }

    /// The width the sidebar has now.
    pub const fn width(&self) -> f32 {
        self.settings.width
    }

    /// The open thread.
    pub const fn selected(&self) -> Option<ThreadId> {
        self.selected
    }

    /// Opens the thread.
    pub fn select(&mut self, thread: ThreadId, cx: &mut Context<Self>) {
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
        self.new_thread_menu = (self.new_thread_menu != Some(group)).then_some(group);
        cx.notify();
    }

    /// Whether a "New Thread" menu is open.
    pub const fn new_thread_menu_open(&self) -> bool {
        self.new_thread_menu.is_some()
    }

    /// Creates a thread without a project (#155, "No Project") and opens it once listed.
    pub fn new_thread_without_project(&mut self, cx: &mut Context<Self>) {
        self.new_thread_menu = None;
        cx.notify();
        let runtime = self.host.runtime().clone();
        let created = self
            .host
            .spawn(async move { runtime.create_thread_without_project().await });
        cx.spawn(async move |this, cx| {
            let created = created.await;
            this.update(cx, |this, cx| match created {
                Ok(Ok(thread)) => {
                    this.open_when_listed(thread.id, cx);
                }
                Ok(Err(error)) => {
                    tracing::warn!(%error, "the thread without a project could not be created");
                }
                Err(error) => tracing::warn!(%error, "the creation of the thread stopped"),
            })
            .ok();
        })
        .detach();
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

    /// The rows the sidebar shows, in order, with the folded groups and children left out.
    pub fn rows(&self) -> Vec<Row> {
        let mut pinned = Vec::new();
        let projects: Vec<(&Project, Vec<ThreadRow>)> = self
            .data
            .projects
            .iter()
            .map(|project| {
                let (taken, rest) = split_pinned(&project.threads);
                pinned.extend(taken);
                (project, rest)
            })
            .collect();
        let (taken, loose) = split_pinned(&self.data.threads);
        pinned.extend(taken);
        let bookmarked: Vec<ThreadRow> = self
            .data
            .all_threads()
            .filter(|row| row.marks.bookmarked)
            .cloned()
            .collect();
        let mut rows = Vec::new();
        if !pinned.is_empty() {
            rows.push(Row::Section("Pinned"));
            if !self.settings.is_collapsed(PINNED_GROUP) {
                self.thread_rows(&pinned, &mut rows);
            }
        }
        if !bookmarked.is_empty() {
            rows.push(Row::Section("Bookmarks"));
            if !self.settings.is_collapsed(BOOKMARKS_GROUP) {
                rows.extend(bookmarked.into_iter().map(|mut row| {
                    row.depth = 0;
                    row.has_children = false;
                    Row::Bookmark(row)
                }));
            }
        }
        if !projects.is_empty() {
            rows.push(Row::Section("Projects"));
            if !self.settings.is_collapsed(PROJECTS_GROUP) {
                for (project, threads) in &projects {
                    self.project_rows(project, threads, &mut rows);
                }
            }
        }
        if !self.data.threads.is_empty() {
            rows.push(Row::Section("Threads"));
            if !self.settings.is_collapsed(THREADS_GROUP) {
                self.thread_rows(&loose, &mut rows);
            }
        }
        rows
    }

    fn project_rows(&self, project: &Project, threads: &[ThreadRow], rows: &mut Vec<Row>) {
        rows.push(Row::Project {
            id: project.id,
            name: project.name.clone(),
        });
        if !self.settings.is_collapsed(&project.id.to_string()) {
            self.thread_rows(threads, rows);
        }
    }

    fn thread_rows(&self, threads: &[ThreadRow], rows: &mut Vec<Row>) {
        let mut hidden: HashSet<ThreadId> = HashSet::new();
        for thread in threads {
            if let Some(parent) = thread.parent.filter(|_| thread.depth > 0)
                && (hidden.contains(&parent) || !self.expanded.contains(&parent))
            {
                hidden.insert(thread.id);
                continue;
            }
            rows.push(Row::Thread(thread.clone()));
        }
    }

    /// Reads the threads again. A read already under way reads once more when it ends.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        if self.reloading {
            self.reload_again = true;
            return;
        }
        self.reloading = true;
        let host = Arc::clone(&self.host);
        cx.spawn(async move |this, cx| {
            loop {
                let runtime = host.runtime().clone();
                let read = host
                    .spawn(async move { SidebarData::load(&runtime).await })
                    .await;
                let again = this.update(cx, |this, cx| {
                    this.apply(read, cx);
                    let again = std::mem::take(&mut this.reload_again);
                    this.reloading = again;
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
                if data != self.data || !self.loaded {
                    let removed = self
                        .selected
                        .filter(|thread| data.thread(*thread).is_none());
                    let neighbor =
                        removed.and_then(|thread| self.unarchived_neighbor(thread, &data));
                    if removed.is_some() {
                        self.selected = None;
                    }
                    self.data = data;
                    self.loaded = true;
                    if let Some(thread) = neighbor {
                        self.select(thread, cx);
                    }
                    cx.notify();
                }
                for thread in std::mem::take(&mut self.opening) {
                    if self.data.thread(thread).is_none() {
                        self.opening.push(thread);
                        continue;
                    }
                    let mut parent = self.data.thread(thread).and_then(|row| row.parent);
                    while let Some(shown) = parent {
                        self.expanded.insert(shown);
                        parent = self.data.thread(shown).and_then(|row| row.parent);
                    }
                    self.select(thread, cx);
                }
            }
            Ok(Err(error)) => tracing::warn!(%error, "the sidebar could not read the threads"),
            Err(error) => tracing::warn!(%error, "the sidebar's read of the threads stopped"),
        }
    }

    /// After the selected thread disappears, prefer the next surviving row, then the previous one.
    fn unarchived_neighbor(&self, thread: ThreadId, data: &SidebarData) -> Option<ThreadId> {
        let mut seen = HashSet::new();
        let rows: Vec<_> = self
            .rows()
            .into_iter()
            .filter_map(|row| match row {
                Row::Thread(row) | Row::Bookmark(row) if seen.insert(row.id) => Some(row.id),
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

    fn render_row(&self, row: Row, first: bool, cx: &Context<Self>) -> AnyElement {
        match row {
            Row::Section(label) => self.render_section(label, first, cx),
            Row::Project { id, name } => self.render_project(id, name, cx),
            Row::Thread(thread) => self.render_thread(thread, "thread", cx),
            Row::Bookmark(thread) => self.render_thread(thread, "bookmark-thread", cx),
        }
    }

    fn render_section(&self, label: &'static str, first: bool, cx: &Context<Self>) -> AnyElement {
        let group = match label {
            "Projects" => PROJECTS_GROUP,
            "Pinned" => PINNED_GROUP,
            "Bookmarks" => BOOKMARKS_GROUP,
            _ => THREADS_GROUP,
        };
        let creates = matches!(label, "Projects" | "Threads");
        let hover = format!("section-header-{group}");
        h_flex()
            .id(SharedString::from(format!("section-{group}")))
            .debug_selector(|| format!("section-{group}"))
            .group(hover.clone())
            .h(px(ROW_HEIGHT))
            .when(!first, |this| this.mt(px(6.)))
            .pl(px(9.))
            .pr_1()
            .justify_between()
            .cursor_pointer()
            .child(Label::new(label).color(Color::Muted))
            .when(creates, |this| {
                this.child(self.render_new_thread_button(group, Some(hover), cx))
            })
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_group(group, cx);
            }))
            .into_any_element()
    }

    fn render_new_thread_button(
        &self,
        group: &'static str,
        hover: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let menu_open = self.new_thread_menu == Some(group);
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
                                this.new_thread_menu = (!menu_open).then_some(group);
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when(menu_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::TopRight)
                        .child(Self::render_new_thread_menu(cx)),
                ))
            })
    }

    /// The menu of the "New Thread" button: "New Thread in", with "No Project".
    fn render_new_thread_menu(cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .id("new-thread-menu")
            .debug_selector(|| "new-thread-menu".to_owned())
            .mt_1()
            .p_1()
            .min_w(px(160.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.new_thread_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .debug_selector(|| "new-thread-in".to_owned())
                    .px_2()
                    .py_0p5()
                    .child(
                        Label::new("New Thread in")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .child(
                h_flex()
                    .id("new-thread-no-project")
                    .debug_selector(|| "new-thread-no-project".to_owned())
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(Label::new("No Project").size(LabelSize::Small))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.new_thread_without_project(cx);
                    })),
            )
    }

    fn render_project(&self, id: WorkspaceId, name: String, cx: &Context<Self>) -> AnyElement {
        let group = id.to_string();
        let folded = self.settings.is_collapsed(&group);
        let selector = format!("project-{id}");
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .h(px(ROW_HEIGHT))
            .pl(px(9.))
            .pr_2()
            .gap(px(7.))
            .cursor_pointer()
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .child(
                Icon::new(if folded {
                    IconName::Folder
                } else {
                    IconName::FolderOpen
                })
                .size(IconSize::Small)
                .color(Color::Muted),
            )
            .child(Label::new(name).truncate())
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_group(&group, cx);
            }))
            .into_any_element()
    }

    fn render_thread(&self, thread: ThreadRow, prefix: &str, cx: &Context<Self>) -> AnyElement {
        let id = thread.id;
        let listed = prefix == "thread";
        let selected = self.selected == Some(id) && listed;
        let expanded = self.expanded.contains(&id);
        #[expect(
            clippy::cast_precision_loss,
            reason = "the depth of a thread is a handful of levels"
        )]
        let indent = (thread.depth as f32).mul_add(CHILD_INDENT, THREAD_INDENT);
        let selector = format!("{prefix}-{id}");
        let indicator = attention_indicator(&thread);
        let marks = listed.then(|| marks(&thread));
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .relative()
            .h(px(ROW_HEIGHT))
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
                let chevron = format!("thread-children-{id}");
                this.child(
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
                        })),
                )
            })
            .child(self.render_title(&thread, !listed))
            .children(marks)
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
            .into_any_element()
    }

    /// The thread's title, the editor while the person renames it, or "Generating title…".
    fn render_title(&self, thread: &ThreadRow, bookmark: bool) -> AnyElement {
        let id = thread.id;
        if let Some(rename) = self
            .rename
            .as_ref()
            .filter(|rename| rename.bookmark == bookmark && rename.thread == id)
        {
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

    fn render_footer(&self) -> impl IntoElement {
        let name = self.account.display_name();
        let letters = initials(&name);
        let note = self.account.sign_in_note();
        h_flex()
            .h(px(36.))
            .flex_none()
            .px(px(9.))
            .justify_between()
            .border_t_1()
            .border_color(color(style::BORDER))
            .child(
                h_flex()
                    .gap_1p5()
                    .min_w_0()
                    .child(
                        div()
                            .debug_selector(move || format!("footer-initials-{letters}"))
                            .size(px(18.))
                            .flex_none()
                            .rounded_full()
                            .bg(color(style::ELEMENT_BACKGROUND))
                            .border_1()
                            .border_color(color(style::BORDER))
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_size(px(8.))
                            .text_color(color(style::TEXT_MUTED))
                            .child(initials(&name)),
                    )
                    .child(
                        div()
                            .debug_selector({
                                let name = name.clone();
                                move || format!("footer-name-{name}")
                            })
                            .min_w_0()
                            .child(Label::new(name).truncate()),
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

/// Splits a list of rows in sidebar order: the pinned threads, each with the threads below it,
/// and the rest.
fn split_pinned(threads: &[ThreadRow]) -> (Vec<ThreadRow>, Vec<ThreadRow>) {
    let (mut pinned, mut rest) = (Vec::new(), Vec::new());
    let mut under: Option<usize> = None;
    for row in threads {
        if let Some(depth) = under {
            if row.depth > depth {
                let mut moved = row.clone();
                moved.depth -= depth;
                pinned.push(moved);
                continue;
            }
            under = None;
        }
        if row.marks.pinned {
            under = Some(row.depth);
            let mut moved = row.clone();
            moved.depth = 0;
            pinned.push(moved);
        } else {
            rest.push(row.clone());
        }
    }
    mark_children(&mut pinned);
    mark_children(&mut rest);
    (pinned, rest)
}

fn mark_children(rows: &mut [ThreadRow]) {
    for index in 0..rows.len() {
        let depth = rows[index].depth;
        rows[index].has_children = rows.get(index + 1).is_some_and(|next| next.depth > depth);
    }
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
                                .child(self.render_new_thread_button(EMPTY_SIDEBAR, None, cx)),
                        )
                    })
                    .children(
                        rows.into_iter()
                            .enumerate()
                            .map(|(index, row)| self.render_row(row, index == 0, cx)),
                    ),
            )
            .child(self.render_footer())
            .when_some(self.thread_menu, |sidebar, menu| {
                sidebar.child(deferred(
                    anchored()
                        .position(menu.position)
                        .child(self.render_thread_menu(menu, cx)),
                ))
            })
            .children(overlay)
            .on_action(cx.listener(|this, _: &::menu::Confirm, _, cx| this.confirm_rename(cx)))
            .on_action(cx.listener(|this, _: &::menu::Cancel, _, cx| this.cancel_rename(cx)))
    }
}
