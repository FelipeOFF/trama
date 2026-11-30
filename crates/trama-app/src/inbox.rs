//! The local Inbox (#152, L30), the popover of the sidebar's `inbox-trigger`.
//!
//! It gathers what happened while the person was not looking: the open permission requests and
//! questions, the subagents' child threads, the forks of Fork Thread and Start Review (L59), the
//! turns that finished or failed and the usage limit, the newest first.
//!
//! As the reference's `InboxPopover`: the title "Inbox", the filter "All"/"Unread" (⌘2/⌘1),
//! the notifications under a header for each day ("Today", "Yesterday"…), "Mark All As Read"
//! (⌘⇧R), "Load Older Notifications" and, on a click, the notification's thread opens. ↑ and ↓
//! select a notification, and the footer's "Mark As Read" reads only it and "Open" (⌘↩) opens it
//! (#160). The reference keeps its notifications on its server; the runtime keeps these in
//! the instance's database with whether they were read (L58), and the Inbox reads them a page at
//! a time. An open request's notification lives in memory, with the request.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use gpui::{
    ClickEvent, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, ScrollHandle, Task,
};
use tokio::sync::mpsc;
use trama_core::ThreadId;
use trama_runtime::{
    ForkKind, InboxId, InboxNotification, InboxPage, InboxSubject, InstanceEvent, NotificationId,
    RuntimeError,
};
use ui::prelude::*;

use crate::attention::{RequestCard, USAGE_LIMIT, time_of_day, usage_limit_notice};
use crate::host::Host;
use crate::sidebar::Sidebar;
use crate::sidebar_data::UNTITLED;
use crate::style::{self, color};
use crate::thread_list::TimeBucket;
use crate::{
    MarkAllInboxNotificationsRead, OpenInboxNotification, ShowAllInboxNotifications,
    ShowUnreadInboxNotifications,
};

/// The empty Inbox, as the reference.
pub const NO_NOTIFICATIONS: &str = "No notifications yet";
/// The empty Inbox under "Unread", as the reference.
pub const NO_UNREAD_NOTIFICATIONS: &str = "No unread notifications";
/// The empty Inbox under "Unread" with older pages not loaded yet, as the reference.
pub const NO_UNREAD_LOADED: &str = "No unread notifications in the loaded pages";
/// The Inbox before its first page comes back, as the reference.
pub const LOADING_NOTIFICATIONS: &str = "Loading notifications…";
/// The button that brings the next page, as the reference, and its text while it loads.
pub const LOAD_OLDER: &str = "Load Older Notifications";
pub const LOADING: &str = "Loading…";
/// The notification of a subagent's child thread, as the reference's prefix.
pub const SUBAGENT_CREATED: &str = "Subagent created";
/// The notification of a fork of Fork Thread or Start Review, as the reference's prefix.
pub const FORK_CREATED: &str = "Fork created";
/// The notification of a thread of Merge or of "Create Merge Skill", as the reference's prefix
/// (L59, `m6-reference-shell.md` §7).
pub const SUBTHREAD_CREATED: &str = "Subthread created";
pub const TURN_FINISHED: &str = "Turn finished";
pub const TURN_FAILED: &str = "Turn failed";
/// The footer's buttons on the selected notification, as the reference.
pub const MARK_AS_READ: &str = "Mark As Read";
pub const MARKING_AS_READ: &str = "Marking As Read…";
pub const OPEN: &str = "Open";
/// The reference's message when one notification could not be marked read.
pub const MARK_READ_FAILED: &str = "Could not mark the notification as read. Please try again.";

/// The notifications of a day of the Inbox, under its header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxSection<'a> {
    /// The id of the day, as the sidebar's grouping by time names it: `today`, `yesterday`,
    /// `this_week`, `month-2026-11`.
    pub group: String,
    /// The header: "Today", "Yesterday", "This Week", the month.
    pub label: String,
    pub items: Vec<&'a InboxItem>,
}

/// Which notifications the Inbox shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InboxFilter {
    #[default]
    All,
    Unread,
}

/// A notification of the Inbox.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxItem {
    pub notification: InboxNotification,
}

impl InboxItem {
    /// Unique among the notifications of the Inbox.
    pub const fn id(&self) -> InboxId {
        self.notification.id
    }

    /// Whether the person read it.
    pub const fn read(&self) -> bool {
        self.notification.read
    }

    const fn stored(&self) -> Option<NotificationId> {
        match self.notification.id {
            InboxId::Stored(id) => Some(id),
            InboxId::Request(_) => None,
        }
    }

    /// What kind of notification it is, as the ids of its elements name it.
    pub const fn kind(&self) -> &'static str {
        match self.notification.subject {
            InboxSubject::Request(_) => "request",
            InboxSubject::SubagentCreated { .. } => "subagent",
            InboxSubject::ForkCreated { .. } => "fork",
            InboxSubject::TurnFinished { .. } => "finished",
            InboxSubject::TurnFailed { .. } => "failed",
            InboxSubject::UsageLimit { .. } => "usage-limit",
            _ => "other",
        }
    }

    /// What the notification says before the thread's title, and the detail below it.
    pub fn label(&self) -> (String, Option<String>) {
        match &self.notification.subject {
            InboxSubject::Request(open) => {
                let card = RequestCard::new(open);
                (card.kind.to_owned(), Some(card.text))
            }
            InboxSubject::SubagentCreated { .. } => (SUBAGENT_CREATED.to_owned(), None),
            InboxSubject::ForkCreated {
                kind: ForkKind::Land | ForkKind::MergeSkill,
                ..
            } => (SUBTHREAD_CREATED.to_owned(), None),
            InboxSubject::ForkCreated { .. } => (FORK_CREATED.to_owned(), None),
            InboxSubject::TurnFinished { .. } => (TURN_FINISHED.to_owned(), None),
            InboxSubject::TurnFailed { message, .. } => {
                let first = message.lines().next().unwrap_or_default().to_owned();
                (TURN_FAILED.to_owned(), Some(first))
            }
            InboxSubject::UsageLimit {
                resume_at: Some(at),
                will_resume: true,
                ..
            } => (USAGE_LIMIT.to_owned(), Some(usage_limit_notice(*at))),
            InboxSubject::UsageLimit { resume_at, .. } => (
                USAGE_LIMIT.to_owned(),
                resume_at.map(|at| format!("The usage limit resets at {}.", time_of_day(at))),
            ),
            _ => ("Notification".to_owned(), None),
        }
    }
}

/// Where "Mark As Read" of the selected notification stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkState {
    Idle,
    Pending,
    Failed,
}

/// What "Mark As Read" did to the notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Marked {
    /// An open request, read in memory.
    Request,
    /// A kept notification, with the database's count of unread ones after it.
    Kept(usize),
    Failed,
}

/// What the Inbox asks of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxEvent {
    /// The person activated a notification: its thread opens.
    Open(ThreadId),
    /// The popover closes.
    Dismiss,
}

enum Command {
    Refresh,
    LoadOlder,
    MarkAllRead,
    MarkRead(InboxId),
    Open(InboxId),
}

/// The Inbox's notifications, its filter and its popover.
pub struct Inbox {
    host: Arc<Host>,
    sidebar: Entity<Sidebar>,
    /// The newest first: the open requests and the loaded pages of the kept notifications.
    items: Vec<InboxItem>,
    /// Whether the first page came back.
    loaded: bool,
    /// Whether older kept notifications remain to load.
    older: bool,
    /// The page of older notifications on its way, if one is.
    loading_older: bool,
    /// How many kept notifications the person has not read, the ones not loaded too.
    kept_unread: usize,
    filter: InboxFilter,
    /// The notification the footer acts on; the first one shown when `None` or hidden.
    selected: Option<InboxId>,
    scroll: ScrollHandle,
    /// "Mark As Read" of the selected notification.
    marking: MarkState,
    focus: FocusHandle,
    commands: mpsc::UnboundedSender<Command>,
    _events: Task<()>,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox")
            .field("items", &self.items)
            .field("loaded", &self.loaded)
            .field("older", &self.older)
            .field("filter", &self.filter)
            .finish_non_exhaustive()
    }
}

impl EventEmitter<InboxEvent> for Inbox {}

impl Focusable for Inbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Inbox {
    /// The Inbox, which reads its first page and follows the instance channel from now on. The
    /// sidebar gives the threads their current titles.
    pub fn new(host: Arc<Host>, sidebar: Entity<Sidebar>, cx: &mut Context<Self>) -> Self {
        let (commands, receiver) = mpsc::unbounded_channel();
        let events = Self::follow_events(Arc::clone(&host), receiver, cx);
        Self {
            host,
            sidebar,
            items: Vec::new(),
            loaded: false,
            older: false,
            loading_older: false,
            kept_unread: 0,
            filter: InboxFilter::All,
            selected: None,
            scroll: ScrollHandle::new(),
            marking: MarkState::Idle,
            focus: cx.focus_handle(),
            commands,
            _events: events,
        }
    }

    /// Applies each database result before starting the next operation, so a delayed page
    /// cannot bring back deleted rows or undo a read.
    fn follow_events(
        host: Arc<Host>,
        mut commands: mpsc::UnboundedReceiver<Command>,
        cx: &Context<Self>,
    ) -> Task<()> {
        let mut events = host.runtime().subscribe_inbox();
        cx.spawn(async move |this, cx| {
            let runtime = host.runtime().clone();
            let first = host
                .spawn(async move { runtime.inbox_page(None).await })
                .await;
            if this
                .update(cx, |this, cx| this.install_page(first, cx))
                .is_err()
            {
                return;
            }
            loop {
                let applied = tokio::select! {
                    Some(command) = commands.recv() => Self::apply_command(&host, &this, cx, command).await,
                    Some(event) = events.recv() => Self::apply_event(&host, &this, cx, event).await,
                    else => break,
                };
                if applied.is_err() {
                    break;
                }
            }
        })
    }

    #[expect(
        clippy::future_not_send,
        reason = "GPUI drives this future on the UI thread"
    )]
    async fn apply_event(
        host: &Host,
        inbox: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        event: InstanceEvent,
    ) -> gpui::Result<()> {
        let runtime = host.runtime().clone();
        match event {
            InstanceEvent::RequestOpened { .. } => {
                let made = host
                    .spawn(async move { runtime.inbox_notification(&event).await })
                    .await;
                inbox.update(cx, |this, cx| {
                    if let Some(Some(notification)) = Self::result(made) {
                        this.push_request(notification, cx);
                    }
                })?;
            }
            InstanceEvent::RequestClosed { .. } => {
                inbox.update(cx, |this, cx| this.forget(&event, cx))?;
            }
            _ => {
                let newest = inbox.update(cx, |this, cx| {
                    this.forget(&event, cx);
                    this.newest()
                })?;
                let newer = host
                    .spawn(async move { runtime.inbox_since(newest).await })
                    .await;
                inbox.update(cx, |this, cx| {
                    this.install_newer(newer, newest.is_none(), cx);
                })?;
            }
        }
        Ok(())
    }

    #[expect(
        clippy::future_not_send,
        reason = "GPUI drives this future on the UI thread"
    )]
    async fn apply_command(
        host: &Host,
        inbox: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        command: Command,
    ) -> gpui::Result<()> {
        let runtime = host.runtime().clone();
        match command {
            Command::Refresh => {
                let oldest = inbox.read_with(cx, |this, _| this.oldest())?;
                let page = host
                    .spawn(async move { runtime.inbox_loaded_since(oldest).await })
                    .await;
                inbox.update(cx, |this, cx| {
                    if let Some(page) = Self::result(page) {
                        this.refresh_items(page);
                        cx.notify();
                    }
                })?;
            }
            Command::LoadOlder => {
                let before = inbox.read_with(cx, |this, _| this.oldest())?;
                let page = host
                    .spawn(async move { runtime.inbox_page(before).await })
                    .await;
                inbox.update(cx, |this, cx| {
                    this.loading_older = false;
                    this.install_page(page, cx);
                })?;
            }
            Command::MarkAllRead => {
                let saved = host
                    .spawn(async move { runtime.mark_all_inbox_read().await })
                    .await;
                inbox.update(cx, |this, cx| {
                    if Self::result(saved).is_some() {
                        for item in &mut this.items {
                            item.notification.read = true;
                        }
                        this.kept_unread = 0;
                        cx.notify();
                    }
                })?;
            }
            Command::MarkRead(id) => {
                let saved = match id {
                    InboxId::Stored(kept) => Self::result(
                        host.spawn(async move { runtime.mark_inbox_read(kept).await })
                            .await,
                    )
                    .map_or(Marked::Failed, Marked::Kept),
                    InboxId::Request(_) => Marked::Request,
                };
                inbox.update(cx, |this, cx| this.marked(id, saved, cx))?;
            }
            Command::Open(id) => Self::apply_open(host, inbox, cx, id).await?,
        }
        Ok(())
    }

    #[expect(
        clippy::future_not_send,
        reason = "GPUI drives this future on the UI thread"
    )]
    async fn apply_open(
        host: &Host,
        inbox: &gpui::WeakEntity<Self>,
        cx: &mut gpui::AsyncApp,
        id: InboxId,
    ) -> gpui::Result<()> {
        let runtime = host.runtime().clone();
        let item = inbox.read_with(cx, |this, _| {
            this.items
                .iter()
                .find(|item| item.id() == id)
                .map(|item| (item.notification.thread, item.read()))
        })?;
        if let Some((thread, read)) = item {
            let unread = if let (InboxId::Stored(kept), false) = (id, read) {
                Self::result(
                    host.spawn(async move { runtime.mark_inbox_read(kept).await })
                        .await,
                )
            } else {
                None
            };
            inbox.update(cx, |this, cx| this.open(id, thread, unread, cx))?;
        }
        Ok(())
    }

    fn refresh_items(&mut self, page: InboxPage) {
        self.older = page.older;
        self.kept_unread = page.unread;
        let newest = self.newest();
        let fresh_count = page.notifications.iter().take_while(|notification| {
            matches!(notification.id, InboxId::Stored(id) if newest.is_none_or(|latest| id > latest))
        }).count();
        let mut notifications = page.notifications.into_iter();
        let fresh: Vec<_> = notifications
            .by_ref()
            .take(fresh_count)
            .map(|notification| InboxItem { notification })
            .collect();
        let mut persisted: HashMap<_, _> = notifications
            .map(|notification| (notification.id, notification))
            .collect();
        self.items.retain_mut(|item| {
            if item.stored().is_none() {
                return true;
            }
            let Some(notification) = persisted.remove(&item.id()) else {
                return false;
            };
            item.notification = notification;
            true
        });
        self.items.splice(0..0, fresh);
    }

    fn install_page(
        &mut self,
        first: Result<Result<InboxPage, RuntimeError>, impl std::fmt::Display>,
        cx: &mut Context<Self>,
    ) {
        self.loaded = true;
        if let Some(page) = Self::result(first) {
            self.older = page.older;
            self.kept_unread = page.unread;
            self.items.extend(
                page.notifications
                    .into_iter()
                    .map(|notification| InboxItem { notification }),
            );
        }
        cx.notify();
    }

    fn install_newer(
        &mut self,
        newer: Result<Result<InboxPage, RuntimeError>, impl std::fmt::Display>,
        first_page: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(page) = Self::result(newer) else {
            return;
        };
        if first_page {
            self.older = page.older;
        }
        self.kept_unread = page.unread;
        self.items.splice(
            0..0,
            page.notifications
                .into_iter()
                .map(|notification| InboxItem { notification }),
        );
        cx.notify();
    }

    fn result<T>(result: Result<Result<T, RuntimeError>, impl std::fmt::Display>) -> Option<T> {
        match result {
            Ok(Ok(value)) => Some(value),
            Ok(Err(error)) => {
                tracing::warn!(%error, "the inbox database operation failed");
                None
            }
            Err(error) => {
                tracing::warn!(%error, "the inbox database task stopped");
                None
            }
        }
    }

    /// The newest kept notification loaded, which the newer ones come after.
    fn newest(&self) -> Option<NotificationId> {
        self.items.iter().find_map(InboxItem::stored)
    }

    /// The oldest kept notification loaded, which the older pages come before.
    fn oldest(&self) -> Option<NotificationId> {
        self.items.iter().rev().find_map(InboxItem::stored)
    }

    /// Takes out what the event ends: a request that closed, or a deleted thread's notifications.
    fn forget(&mut self, event: &InstanceEvent, cx: &mut Context<Self>) {
        let before = self.items.len();
        match *event {
            InstanceEvent::RequestClosed { request, .. } => self
                .items
                .retain(|item| item.id() != InboxId::Request(request)),
            InstanceEvent::ThreadDeleted { thread } => {
                self.items.retain(|item| item.notification.thread != thread);
            }
            _ => {}
        }
        if self.items.len() != before {
            cx.notify();
        }
    }

    fn push_request(&mut self, notification: InboxNotification, cx: &mut Context<Self>) {
        // A request opening during subscription can arrive in both the snapshot and the stream.
        if self.items.iter().any(|item| item.id() == notification.id) {
            return;
        }
        self.items.insert(0, InboxItem { notification });
        cx.notify();
    }

    /// Brings the page of notifications older than the loaded ones.
    pub fn load_older(&mut self, cx: &mut Context<Self>) {
        if !self.older || self.loading_older {
            return;
        }
        self.loading_older = self.commands.send(Command::LoadOlder).is_ok();
        cx.notify();
    }

    /// Reads again the loaded notifications as the popover opens, with the first one selected.
    pub(crate) fn refresh(&mut self) {
        self.selected = None;
        self.scroll.scroll_to_item(0);
        if self.marking == MarkState::Failed {
            self.marking = MarkState::Idle;
        }
        let _ = self.commands.send(Command::Refresh);
    }

    /// Every notification loaded, the newest first.
    pub fn items(&self) -> &[InboxItem] {
        &self.items
    }

    /// Whether the first page came back.
    pub const fn loaded(&self) -> bool {
        self.loaded
    }

    /// Whether older notifications remain to load.
    pub const fn has_older(&self) -> bool {
        self.older
    }

    /// The notifications the filter shows, the newest first.
    pub fn visible(&self) -> impl Iterator<Item = &InboxItem> {
        self.items
            .iter()
            .filter(|item| self.filter == InboxFilter::All || !item.read())
    }

    /// How many notifications the person has not read, the kept ones not loaded too.
    pub fn unread(&self) -> usize {
        let requests = self
            .items
            .iter()
            .filter(|item| item.stored().is_none() && !item.read())
            .count();
        requests + self.kept_unread
    }

    /// What the Inbox says when the filter shows nothing.
    pub const fn empty_text(&self) -> &'static str {
        match self.filter {
            _ if !self.loaded => LOADING_NOTIFICATIONS,
            InboxFilter::All => NO_NOTIFICATIONS,
            InboxFilter::Unread if self.older => NO_UNREAD_LOADED,
            InboxFilter::Unread => NO_UNREAD_NOTIFICATIONS,
        }
    }

    pub const fn filter(&self) -> InboxFilter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: InboxFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
    }

    /// Marks every notification as read ("Mark All As Read"), the ones not loaded too.
    pub fn mark_all_read(&self) {
        let _ = self.commands.send(Command::MarkAllRead);
    }

    /// Reads the notification and opens its thread.
    pub fn activate(&self, id: InboxId) {
        let _ = self.commands.send(Command::Open(id));
    }

    fn open(
        &mut self,
        id: InboxId,
        thread: ThreadId,
        unread: Option<usize>,
        cx: &mut Context<Self>,
    ) {
        if let Some(unread) = unread {
            self.kept_unread = unread;
        }
        if (unread.is_some() || matches!(id, InboxId::Request(_)))
            && let Some(item) = self.items.iter_mut().find(|item| item.id() == id)
        {
            item.notification.read = true;
        }
        cx.emit(InboxEvent::Open(thread));
        cx.notify();
    }

    /// The notifications the filter shows under the header of their day, the newest day first.
    pub fn sections(&self) -> Vec<InboxSection<'_>> {
        let now = self.host.runtime().local_now();
        let mut days: BTreeMap<TimeBucket, Vec<&InboxItem>> = BTreeMap::new();
        for item in self.visible() {
            days.entry(TimeBucket::for_timestamp(item.notification.at, &now))
                .or_default()
                .push(item);
        }
        days.into_iter()
            .map(|(day, items)| InboxSection {
                group: day.group(),
                label: day.label(&now),
                items,
            })
            .collect()
    }

    /// The notifications in the order the popover shows them.
    fn shown(&self) -> Vec<&InboxItem> {
        self.sections()
            .into_iter()
            .flat_map(|section| section.items)
            .collect()
    }

    /// The notification the footer acts on: the one selected, or the first one shown.
    pub fn selected(&self) -> Option<&InboxItem> {
        let shown = self.shown();
        self.selected
            .and_then(|id| shown.iter().find(|item| item.id() == id).copied())
            .or_else(|| shown.first().copied())
    }

    /// Selects the notification, as the pointer over it does.
    pub fn select(&mut self, id: InboxId, cx: &mut Context<Self>) {
        if self.selected != Some(id) {
            self.selected = Some(id);
            cx.notify();
        }
    }

    /// Selects the notification below the selected one (↓), or above it (↑).
    pub fn select_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows: Vec<_> = self
            .sections()
            .into_iter()
            .flat_map(|section| {
                std::iter::once(None).chain(section.items.into_iter().map(|item| Some(item.id())))
            })
            .enumerate()
            .filter_map(|(row, id)| id.map(|id| (row, id)))
            .collect();
        if rows.is_empty() {
            return;
        }
        let current = self
            .selected
            .and_then(|selected| rows.iter().position(|(_, id)| *id == selected))
            .unwrap_or(0);
        let step = if forward { 1 } else { rows.len() - 1 };
        let (row, id) = rows[(current + step) % rows.len()];
        self.select(id, cx);
        self.scroll.scroll_to_item(row);
        cx.notify();
    }

    /// Marks only the selected notification as read ("Mark As Read").
    pub fn mark_selected_read(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self
            .selected()
            .filter(|item| !item.read())
            .map(InboxItem::id)
        else {
            return;
        };
        if self.marking == MarkState::Pending {
            return;
        }
        if self.commands.send(Command::MarkRead(id)).is_ok() {
            self.marking = MarkState::Pending;
            cx.notify();
        }
    }

    /// Reads the selected notification and opens its thread ("Open", ⌘↩).
    pub fn open_selected(&self) {
        if let Some(id) = self.selected().map(InboxItem::id) {
            self.activate(id);
        }
    }

    /// Applies what "Mark As Read" did to the notification.
    fn marked(&mut self, id: InboxId, saved: Marked, cx: &mut Context<Self>) {
        self.marking = MarkState::Idle;
        match saved {
            Marked::Failed => {
                self.marking = MarkState::Failed;
                cx.notify();
                return;
            }
            Marked::Kept(unread) => self.kept_unread = unread,
            Marked::Request => {}
        }
        if let Some(item) = self.items.iter_mut().find(|item| item.id() == id) {
            item.notification.read = true;
        }
        cx.notify();
    }

    fn render_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let filter = |id: &'static str, label: &'static str, value: InboxFilter| {
            let checked = self.filter == value;
            div()
                .id(id)
                .debug_selector(move || {
                    if checked {
                        format!("{id}-checked")
                    } else {
                        id.to_owned()
                    }
                })
                .px_1p5()
                .py_0p5()
                .rounded_sm()
                .cursor_pointer()
                .when(checked, |this| this.bg(color(style::ROW_SELECTED)))
                .hover(|this| this.bg(color(style::ROW_HOVER)))
                .child(Label::new(label).size(LabelSize::Small).color(if checked {
                    Color::Default
                } else {
                    Color::Muted
                }))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.set_filter(value, cx);
                }))
        };
        h_flex()
            .px_3()
            .py_2()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(Label::new("Inbox").weight(gpui::FontWeight::MEDIUM))
            .child(
                h_flex()
                    .gap_0p5()
                    .child(filter("inbox-filter-all", "All", InboxFilter::All))
                    .child(filter("inbox-filter-unread", "Unread", InboxFilter::Unread)),
            )
    }

    fn render_item(
        item: &InboxItem,
        title: &str,
        selected: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (label, detail) = item.label();
        let selector = format!("inbox-item-{}-{}", item.kind(), item.notification.thread);
        let unread = (!item.read()).then(|| format!("{selector}-unread"));
        let chosen = selected.then(|| format!("{selector}-selected"));
        let id = item.id();
        let element = match id {
            InboxId::Stored(kept) => format!("inbox-item-{}", kept.get()),
            InboxId::Request(request) => format!("inbox-item-request-{}", request.get()),
        };
        h_flex()
            .id(SharedString::from(element))
            .debug_selector(move || selector)
            .w_full()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_start()
            .cursor_pointer()
            .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                if *hovered {
                    this.select(id, cx);
                }
            }))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, _| this.activate(id)))
            .child(
                div().pt(px(7.)).w(px(6.)).flex_none().child(
                    div()
                        .when_some(unread, |this, unread| {
                            this.debug_selector(move || unread).bg(color(style::ACCENT))
                        })
                        .size(px(6.))
                        .rounded_full(),
                ),
            )
            .child(
                v_flex()
                    .when_some(chosen, |this, chosen| this.debug_selector(move || chosen))
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .gap_1()
                            .min_w_0()
                            .child(
                                Label::new(format!("{label}:"))
                                    .size(LabelSize::Small)
                                    .color(Color::Muted)
                                    .flex_none(),
                            )
                            .child(
                                Label::new(title.to_owned())
                                    .size(LabelSize::Small)
                                    .truncate(),
                            ),
                    )
                    .when_some(detail.filter(|text| !text.is_empty()), |this, detail| {
                        this.child(
                            Label::new(detail)
                                .size(LabelSize::XSmall)
                                .color(Color::Muted)
                                .truncate(),
                        )
                    }),
            )
            .child(
                Label::new(time_of_day(item.notification.at))
                    .size(LabelSize::XSmall)
                    .color(Color::Disabled)
                    .flex_none(),
            )
            .into_any_element()
    }
}

impl Inbox {
    fn render_section_header(section: &InboxSection<'_>) -> AnyElement {
        let selector = format!("inbox-group-{}", section.group);
        div()
            .debug_selector(move || selector)
            .px_3()
            .pt_2()
            .pb_0p5()
            .child(
                Label::new(section.label.clone())
                    .size(LabelSize::XSmall)
                    .color(Color::Muted),
            )
            .into_any_element()
    }

    /// The footer: "Mark All As Read", and "Mark As Read" and "Open" on the selected one.
    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let selected = self.selected();
        let marking = self.marking == MarkState::Pending;
        let can_mark = selected.is_some_and(|item| !item.read()) && !marking;
        h_flex()
            .px_2()
            .py_1p5()
            .gap_1()
            .justify_between()
            .border_t_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                div()
                    .debug_selector(|| "inbox-mark-all-read".to_owned())
                    .child(
                        Button::new("inbox-mark-all-read", "Mark All As Read")
                            .label_size(LabelSize::Small)
                            .disabled(self.unread() == 0)
                            .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                                this.mark_all_read();
                            })),
                    ),
            )
            .when(self.marking == MarkState::Failed, |this| {
                this.child(
                    div()
                        .debug_selector(|| "inbox-mark-read-error".to_owned())
                        .flex_1()
                        .min_w_0()
                        .child(
                            Label::new(MARK_READ_FAILED)
                                .size(LabelSize::XSmall)
                                .color(Color::Error)
                                .truncate(),
                        ),
                )
            })
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        div()
                            .debug_selector(move || {
                                if can_mark {
                                    "inbox-footer-mark-read".to_owned()
                                } else {
                                    "inbox-footer-mark-read-disabled".to_owned()
                                }
                            })
                            .child(
                                Button::new(
                                    "inbox-footer-mark-read",
                                    if marking {
                                        MARKING_AS_READ
                                    } else {
                                        MARK_AS_READ
                                    },
                                )
                                .label_size(LabelSize::Small)
                                .disabled(!can_mark)
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, _, cx| {
                                        this.mark_selected_read(cx);
                                    },
                                )),
                            ),
                    )
                    .child(
                        div()
                            .debug_selector(|| "inbox-footer-open".to_owned())
                            .child(
                                Button::new("inbox-footer-open", OPEN)
                                    .label_size(LabelSize::Small)
                                    .disabled(selected.is_none())
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, _| {
                                        this.open_selected();
                                    })),
                            ),
                    ),
            )
    }

    /// "Load Older Notifications", or "Loading…" while the page is on its way.
    fn render_load_older(&self, cx: &Context<Self>) -> impl IntoElement {
        let loading = self.loading_older;
        div()
            .debug_selector(|| "inbox-load-older".to_owned())
            .px_2()
            .py_1()
            .child(
                Button::new(
                    "inbox-load-older",
                    if loading { LOADING } else { LOAD_OLDER },
                )
                .full_width()
                .label_size(LabelSize::Small)
                .disabled(loading)
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.load_older(cx))),
            )
    }
}

impl Render for Inbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.sidebar.read(cx).data();
        let titles: HashMap<_, _> = data
            .all_threads()
            .chain(&data.archived)
            .map(|row| (row.id, row.title.as_str()))
            .collect();
        let selected = self.selected().map(InboxItem::id);
        let mut items: Vec<AnyElement> = Vec::new();
        for section in self.sections() {
            items.push(Self::render_section_header(&section));
            items.extend(section.items.iter().map(|item| {
                let title = titles
                    .get(&item.notification.thread)
                    .copied()
                    .or(item.notification.title.as_deref())
                    .unwrap_or(UNTITLED);
                Self::render_item(item, title, selected == Some(item.id()), cx)
            }));
        }
        let empty = self.empty_text();
        v_flex()
            .id("inbox-popover")
            .debug_selector(|| "inbox-popover".to_owned())
            .key_context("Inbox")
            .track_focus(&self.focus)
            .occlude()
            .w(px(360.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .text_color(color(style::TEXT))
            .on_action(cx.listener(|this, _: &ShowAllInboxNotifications, _, cx| {
                this.set_filter(InboxFilter::All, cx);
            }))
            .on_action(
                cx.listener(|this, _: &ShowUnreadInboxNotifications, _, cx| {
                    this.set_filter(InboxFilter::Unread, cx);
                }),
            )
            .on_action(
                cx.listener(|this, _: &MarkAllInboxNotificationsRead, _, _| {
                    this.mark_all_read();
                }),
            )
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                this.select_next(true, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                this.select_next(false, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, _, _| this.open_selected()))
            .on_action(cx.listener(|this, _: &OpenInboxNotification, _, _| {
                this.open_selected();
            }))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(InboxEvent::Dismiss)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(InboxEvent::Dismiss)),
            )
            .child(self.render_header(cx))
            .child(
                v_flex()
                    .id("inbox-items")
                    .debug_selector(|| "inbox-items".to_owned())
                    .max_h(px(420.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .py_1()
                    .when(items.is_empty(), |this| {
                        this.child(
                            div()
                                .debug_selector(|| "inbox-empty".to_owned())
                                .px_3()
                                .py_4()
                                .child(
                                    Label::new(empty).size(LabelSize::Small).color(Color::Muted),
                                ),
                        )
                    })
                    .children(items)
                    .when(self.older, |this| this.child(self.render_load_older(cx))),
            )
            .child(self.render_footer(cx))
    }
}
