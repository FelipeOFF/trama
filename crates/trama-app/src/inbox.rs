//! The local Inbox (#152, L30), the popover of the sidebar's `inbox-trigger`.
//!
//! It gathers what happened while the person was not looking, from the instance channel: the
//! open permission requests and questions, the subagents' child threads, the turns that finished
//! or failed and the usage limit, the newest first.
//!
//! As the reference's `InboxPopover`: the title "Inbox", the filter "All"/"Unread" (⌘2/⌘1),
//! "Mark All As Read" (⌘⇧R) and, on a click, the notification's thread opens. The reference's
//! notifications come from its server, with invitations and forks; these live in the app's
//! memory from the moment it opened.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{ClickEvent, Entity, EventEmitter, FocusHandle, Focusable, MouseButton, Task};
use trama_core::ThreadId;
use trama_runtime::{InboxNotification, InboxSubject, InstanceEvent};
use ui::prelude::*;

use crate::attention::{RequestCard, USAGE_LIMIT, time_of_day, usage_limit_notice};
use crate::host::Host;
use crate::sidebar::Sidebar;
use crate::sidebar_data::UNTITLED;
use crate::style::{self, color};
use crate::{
    MarkAllInboxNotificationsRead, ShowAllInboxNotifications, ShowUnreadInboxNotifications,
};

/// The empty Inbox, as the reference.
pub const NO_NOTIFICATIONS: &str = "No notifications yet";
/// The empty Inbox under "Unread", as the reference.
pub const NO_UNREAD_NOTIFICATIONS: &str = "No unread notifications";
/// The notification of a subagent's child thread, as the reference's prefix.
pub const SUBAGENT_CREATED: &str = "Subagent created";
pub const TURN_FINISHED: &str = "Turn finished";
pub const TURN_FAILED: &str = "Turn failed";

/// Which notifications the Inbox shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InboxFilter {
    #[default]
    All,
    Unread,
}

/// A notification of the Inbox and whether the person read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboxItem {
    /// Unique among the notifications of the Inbox.
    pub id: u64,
    pub notification: InboxNotification,
    pub read: bool,
}

impl InboxItem {
    /// What kind of notification it is, as the ids of its elements name it.
    pub const fn kind(&self) -> &'static str {
        match self.notification.subject {
            InboxSubject::Request(_) => "request",
            InboxSubject::SubagentCreated { .. } => "subagent",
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

/// What the Inbox asks of the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboxEvent {
    /// The person activated a notification: its thread opens.
    Open(ThreadId),
    /// The popover closes.
    Dismiss,
}

/// The Inbox's notifications, its filter and its popover.
pub struct Inbox {
    sidebar: Entity<Sidebar>,
    /// The newest first.
    items: Vec<InboxItem>,
    next_id: u64,
    filter: InboxFilter,
    focus: FocusHandle,
    _events: Task<()>,
}

impl std::fmt::Debug for Inbox {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Inbox")
            .field("items", &self.items)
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
    /// An empty Inbox that follows the instance channel from now on. The sidebar gives the
    /// threads their current titles.
    pub fn new(host: Arc<Host>, sidebar: Entity<Sidebar>, cx: &mut Context<Self>) -> Self {
        let events = Self::follow_events(&host, cx);
        Self {
            sidebar,
            items: Vec::new(),
            next_id: 0,
            filter: InboxFilter::All,
            focus: cx.focus_handle(),
            _events: events,
        }
    }

    /// Reads the Inbox's instance events in order, even while a notification waits on the database.
    fn follow_events(host: &Arc<Host>, cx: &Context<Self>) -> Task<()> {
        let mut events = host.runtime().subscribe_inbox();
        let host = Arc::clone(host);
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                let runtime = host.runtime().clone();
                let read = event.clone();
                let made = host
                    .spawn(async move { runtime.inbox_notification(&read).await })
                    .await;
                let applied = this.update(cx, |this, cx| {
                    this.forget(&event, cx);
                    match made {
                        Ok(Ok(Some(notification))) => this.push(notification, cx),
                        Ok(Ok(None)) => {}
                        Ok(Err(error)) => {
                            tracing::warn!(%error, "the inbox could not read a notification");
                        }
                        Err(error) => tracing::warn!(%error, "the inbox's read stopped"),
                    }
                });
                if applied.is_err() {
                    break;
                }
            }
        })
    }

    /// Takes out what the event ends: a request that closed, or a deleted thread's notifications.
    fn forget(&mut self, event: &InstanceEvent, cx: &mut Context<Self>) {
        let before = self.items.len();
        match *event {
            InstanceEvent::RequestClosed { request, .. } => self.items.retain(|item| {
                !matches!(&item.notification.subject, InboxSubject::Request(open) if open.key == request)
            }),
            InstanceEvent::ThreadDeleted { thread } => self
                .items
                .retain(|item| item.notification.thread != thread),
            _ => {}
        }
        if self.items.len() != before {
            cx.notify();
        }
    }

    fn push(&mut self, notification: InboxNotification, cx: &mut Context<Self>) {
        // A request opening during subscription can arrive in both the snapshot and the stream.
        if let InboxSubject::Request(open) = &notification.subject
            && self.items.iter().any(|item| {
                matches!(&item.notification.subject, InboxSubject::Request(other) if other.key == open.key)
            })
        {
            return;
        }
        self.items.insert(
            0,
            InboxItem {
                id: self.next_id,
                notification,
                read: false,
            },
        );
        self.next_id += 1;
        cx.notify();
    }

    /// Every notification, the newest first.
    pub fn items(&self) -> &[InboxItem] {
        &self.items
    }

    /// The notifications the filter shows, the newest first.
    pub fn visible(&self) -> impl Iterator<Item = &InboxItem> {
        self.items
            .iter()
            .filter(|item| self.filter == InboxFilter::All || !item.read)
    }

    /// How many notifications the person has not read.
    pub fn unread(&self) -> usize {
        self.items.iter().filter(|item| !item.read).count()
    }

    pub const fn filter(&self) -> InboxFilter {
        self.filter
    }

    pub fn set_filter(&mut self, filter: InboxFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
    }

    /// Marks every notification as read ("Mark All As Read").
    pub fn mark_all_read(&mut self, cx: &mut Context<Self>) {
        for item in &mut self.items {
            item.read = true;
        }
        cx.notify();
    }

    /// Reads the notification and opens its thread.
    pub fn activate(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(item) = self.items.iter_mut().find(|item| item.id == id) else {
            return;
        };
        item.read = true;
        let thread = item.notification.thread;
        cx.emit(InboxEvent::Open(thread));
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

    fn render_item(item: &InboxItem, title: &str, cx: &Context<Self>) -> AnyElement {
        let (label, detail) = item.label();
        let selector = format!("inbox-item-{}-{}", item.kind(), item.notification.thread);
        let unread = (!item.read).then(|| format!("{selector}-unread"));
        let id = item.id;
        h_flex()
            .id(SharedString::from(format!("inbox-item-{id}")))
            .debug_selector(move || selector)
            .w_full()
            .px_3()
            .py_1p5()
            .gap_2()
            .items_start()
            .cursor_pointer()
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.activate(id, cx)))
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

impl Render for Inbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let data = self.sidebar.read(cx).data();
        let titles: HashMap<_, _> = data
            .all_threads()
            .chain(&data.archived)
            .map(|row| (row.id, row.title.as_str()))
            .collect();
        let items: Vec<AnyElement> = self
            .visible()
            .map(|item| {
                let title = titles
                    .get(&item.notification.thread)
                    .copied()
                    .or(item.notification.title.as_deref())
                    .unwrap_or(UNTITLED);
                Self::render_item(item, title, cx)
            })
            .collect();
        let empty = match self.filter {
            InboxFilter::All => NO_NOTIFICATIONS,
            InboxFilter::Unread => NO_UNREAD_NOTIFICATIONS,
        };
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
                cx.listener(|this, _: &MarkAllInboxNotificationsRead, _, cx| {
                    this.mark_all_read(cx);
                }),
            )
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(InboxEvent::Dismiss)))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|_, _, _, cx| cx.emit(InboxEvent::Dismiss)),
            )
            .child(self.render_header(cx))
            .child(
                v_flex()
                    .id("inbox-items")
                    .max_h(px(420.))
                    .overflow_y_scroll()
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
                    .children(items),
            )
            .child(
                h_flex()
                    .px_2()
                    .py_1p5()
                    .justify_end()
                    .border_t_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(
                        div()
                            .debug_selector(|| "inbox-mark-all-read".to_owned())
                            .child(
                                Button::new("inbox-mark-all-read", "Mark All As Read")
                                    .label_size(LabelSize::Small)
                                    .disabled(self.unread() == 0)
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.mark_all_read(cx);
                                    })),
                            ),
                    ),
            )
    }
}
