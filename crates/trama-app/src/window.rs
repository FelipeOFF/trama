//! The main window (images 2 and 3).
//!
//! The sidebar on the left, with the traffic lights in its title bar, the open thread in the
//! middle, or the τ when no thread is open, and the right-side drawer, with the Highlights panel
//! (#149). The file tree and the Changes panel join the drawer in M6b.

use std::collections::HashMap;
use std::sync::Arc;

use gpui::{DragMoveEvent, Entity, FocusHandle, Focusable as _, FontWeight, Subscription};
use trama_core::{ThreadId, TurnId};
use trama_runtime::ChildKind;
use ui::prelude::*;

use crate::account::AccountProvider;
use crate::composer::Draft;
use crate::highlights_panel::{HIGHLIGHTS_DESCRIPTION, HighlightsPanel};
use crate::host::Host;
use crate::inbox::{Inbox, InboxEvent};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};
use crate::thread_store::{ThreadStore, ThreadStoreEvent};
use crate::thread_view::ThreadView;
use crate::user_menu::{self, UserMenuItem};
use crate::vim_mode;
use crate::{
    FocusNextControl, FocusPreviousControl, NewEmptyThread, OpenKeymap, OpenSettings,
    ResetForkIntroduction, ToggleHighlightsPanel, ToggleInbox, ToggleRightSidebar, ToggleSidebar,
};

/// The height of the title bars, as the reference: `max(1.75 rem, 34 px)`.
pub const TITLE_BAR_HEIGHT: f32 = 34.0;
/// Room left in the sidebar's title bar for the traffic lights.
const TRAFFIC_LIGHTS_WIDTH: f32 = 78.0;
/// The width of the right-side drawer.
const DRAWER_WIDTH: f32 = 280.0;

/// What the person drags to resize the sidebar.
#[derive(Debug, Clone, Copy)]
pub struct DraggedSidebar;

impl Render for DraggedSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The right-side drawer (#149): whether it shows, and whether it shows the Highlights panel.
#[derive(Debug, Clone, Copy)]
struct RightDrawer {
    open: bool,
    highlights: bool,
}

/// The open thread: its title and its view.
struct OpenThread {
    row: ThreadRow,
    view: Entity<ThreadView>,
    read: ReadTranscript,
    _observer: Subscription,
}

#[derive(PartialEq, Eq)]
enum ReadTranscript {
    Loading,
    Through(Option<TurnId>),
}

/// The main window's root view.
pub struct TramaWindow {
    host: Arc<Host>,
    sidebar: Entity<Sidebar>,
    sidebar_open: bool,
    /// The local Inbox (#152), and whether its popover is open.
    inbox: Entity<Inbox>,
    inbox_open: bool,
    drawer: RightDrawer,
    highlights: Entity<HighlightsPanel>,
    thread: Option<OpenThread>,
    stores: HashMap<ThreadId, Entity<ThreadStore>>,
    /// The window's subscription to the events of each store, such as a fork made (#142).
    store_events: HashMap<ThreadId, Subscription>,
    drafts: HashMap<ThreadId, Draft>,
    /// The name of the person of the account, for the card of the rail of messages (#171).
    person: SharedString,
    /// Whether the account lets the person mention people (L14): only with a handle.
    mention_users: bool,
    focus: FocusHandle,
    _subscription: Subscription,
    _sidebar_observer: Subscription,
    _inbox_events: Subscription,
}

impl std::fmt::Debug for TramaWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TramaWindow")
            .field("sidebar_open", &self.sidebar_open)
            .field("thread", &self.open_thread_title())
            .finish_non_exhaustive()
    }
}

impl TramaWindow {
    pub fn new(
        host: Arc<Host>,
        account: Arc<dyn AccountProvider>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        // Before any composer opens, so Vim takes it from the start (#154).
        let vim = vim_mode::vim_mode(&host.runtime().instance().settings());
        if let Err(error) = vim_mode::set_vim_mode(vim, cx) {
            tracing::warn!(%error, "the Vim mode could not be set");
        }
        let person: SharedString = account.display_name().into();
        let mention_users = account.handle().is_some();
        let sidebar = cx.new(|cx| Sidebar::new(Arc::clone(&host), account, cx));
        let subscription = cx.subscribe_in(&sidebar, window, Self::on_sidebar_event);
        let sidebar_observer = cx.observe(&sidebar, Self::refresh_thread);
        let inbox = cx.new(|cx| Inbox::new(Arc::clone(&host), sidebar.clone(), cx));
        let inbox_events = cx.subscribe_in(&inbox, window, Self::on_inbox_event);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self {
            host,
            sidebar,
            sidebar_open: true,
            inbox,
            inbox_open: false,
            drawer: RightDrawer {
                open: false,
                highlights: true,
            },
            highlights: cx.new(HighlightsPanel::new),
            thread: None,
            stores: HashMap::new(),
            store_events: HashMap::new(),
            drafts: HashMap::new(),
            person,
            mention_users,
            focus,
            _subscription: subscription,
            _sidebar_observer: sidebar_observer,
            _inbox_events: inbox_events,
        }
    }

    /// The local Inbox (#152).
    pub const fn inbox(&self) -> &Entity<Inbox> {
        &self.inbox
    }

    /// Whether the Inbox's popover is open.
    pub const fn inbox_open(&self) -> bool {
        self.inbox_open
    }

    /// Opens the Inbox's popover, with the keys on it, or closes it.
    pub fn toggle_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_inbox_open(!self.inbox_open, window, cx);
    }

    fn set_inbox_open(&mut self, open: bool, window: &mut Window, cx: &mut Context<Self>) {
        let open = open && self.sidebar_open;
        if self.inbox_open == open {
            return;
        }
        self.inbox_open = open;
        if open {
            self.inbox.update(cx, |inbox, _| inbox.refresh());
            window.focus(&self.inbox.focus_handle(cx), cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn on_inbox_event(
        &mut self,
        _: &Entity<Inbox>,
        event: &InboxEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.set_inbox_open(false, window, cx);
        if let InboxEvent::Open(thread) = *event {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.open_linked_thread(thread, cx));
        }
    }

    /// Acknowledges the visible transcript, through the last finished turn it includes.
    fn record_read(&mut self, store: Entity<ThreadStore>, cx: &mut Context<Self>) {
        let store = store.read(cx);
        let Some(open) = &mut self.thread else { return };
        let thread = store.thread();
        let seen = store.last_finished();
        if open.row.id != thread || !store.loaded() || open.read == ReadTranscript::Through(seen) {
            return;
        }
        let opening = open.read == ReadTranscript::Loading;
        open.read = ReadTranscript::Through(seen);
        let runtime = self.host.runtime().clone();
        drop(self.host.spawn(async move {
            let result = if opening {
                runtime.mark_thread_seen(thread, seen).await
            } else {
                runtime.mark_thread_view_updated(thread, seen).await
            };
            if let Err(error) = result {
                tracing::warn!(%thread, %error, "the thread could not be marked as read");
            }
        }));
    }

    /// Whether the right-side drawer shows.
    pub const fn right_drawer_open(&self) -> bool {
        self.drawer.open
    }

    /// Whether the drawer shows the Highlights panel when it is open.
    pub const fn highlights_open(&self) -> bool {
        self.drawer.highlights
    }

    /// The Highlights panel of the drawer.
    pub const fn highlights_panel(&self) -> &Entity<HighlightsPanel> {
        &self.highlights
    }

    /// "Toggle Right Sidebar": shows or hides the right-side drawer.
    pub fn toggle_right_drawer(&mut self, cx: &mut Context<Self>) {
        self.drawer.open = !self.drawer.open;
        cx.notify();
    }

    /// Shows or hides the Highlights panel, opening the drawer to show it; a panel shown takes
    /// the focus, so its keys move over the highlights (#160).
    pub fn toggle_highlights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drawer.open {
            self.drawer.highlights = !self.drawer.highlights;
        } else {
            self.drawer.open = true;
            self.drawer.highlights = true;
        }
        if self.drawer.highlights {
            window.focus(&self.highlights.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Points the Highlights panel at the open thread.
    fn sync_highlights(&self, cx: &mut Context<Self>) {
        let view = self.thread_view().cloned();
        self.highlights
            .update(cx, |panel, cx| panel.set_view(view, cx));
    }

    /// The sidebar.
    pub const fn sidebar(&self) -> &Entity<Sidebar> {
        &self.sidebar
    }

    /// The title of the open thread, if one is open.
    pub fn open_thread_title(&self) -> Option<&str> {
        self.thread.as_ref().map(|open| open.row.title.as_str())
    }

    /// The view of the open thread, if one is open.
    pub fn thread_view(&self) -> Option<&Entity<ThreadView>> {
        self.thread.as_ref().map(|open| &open.view)
    }

    /// Whether the sidebar is shown.
    pub const fn sidebar_open(&self) -> bool {
        self.sidebar_open
    }

    /// Shows or hides the sidebar.
    pub fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar_open = !self.sidebar_open;
        if !self.sidebar_open {
            self.set_inbox_open(false, window, cx);
        }
        cx.notify();
    }

    fn on_sidebar_event(
        &mut self,
        sidebar: &Entity<Sidebar>,
        event: &SidebarEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let thread = match *event {
            SidebarEvent::Selected(thread) => thread,
            SidebarEvent::CheckoutChanged(thread) => {
                if let Some(store) = self.stores.get(&thread) {
                    store.update(cx, |store, cx| store.load_place(cx));
                }
                return;
            }
            SidebarEvent::Fork(thread) => {
                self.thread_store(thread, cx)
                    .update(cx, |store, cx| store.fork(None, cx));
                return;
            }
            SidebarEvent::Review(thread) => {
                self.thread_store(thread, cx)
                    .update(cx, ThreadStore::start_review);
                return;
            }
        };
        let Some(row) = sidebar.read(cx).listed_thread(thread).cloned() else {
            return;
        };
        if self
            .thread
            .as_ref()
            .is_some_and(|open| open.row.id == thread)
        {
            return;
        }
        if let Some(open) = &self.thread {
            let view = open.view.read(cx);
            let draft = view.store().read(cx).draft(view.draft_text(cx));
            if !draft.is_empty() {
                self.drafts.insert(open.row.id, draft);
            }
        }
        let host = Arc::clone(&self.host);
        let settings = host.runtime().instance().settings();
        self.stores.retain(|id, store| {
            let store = store.read(cx);
            *id == thread || store.is_busy() || store.terminals().read(cx).is_active(cx)
        });
        self.store_events
            .retain(|id, _| self.stores.contains_key(id));
        let store = self.thread_store(thread, cx);
        let draft = self.drafts.remove(&thread);
        let person = self.person.clone();
        let mention_users = self.mention_users;
        let view = cx.new(|cx| {
            let mut view = ThreadView::new(store.clone(), settings, window, cx);
            view.set_person(person);
            view.set_mention_users(mention_users);
            if let Some(draft) = draft {
                store.update(cx, |store, cx| {
                    store.restore_attachments(draft.attachments);
                    store.restore_work_in(draft.checkout);
                    if let Some(model) = draft.model {
                        store.choose_model(model, cx);
                    }
                });
                let text = view.draft_text(cx);
                let draft = if text.is_empty() {
                    draft.text
                } else {
                    format!("{text}\n\n{}", draft.text)
                };
                view.set_draft(&draft, window, cx);
            }
            view
        });
        let observer = cx.observe(&store, Self::record_read);
        self.thread = Some(OpenThread {
            row,
            view,
            read: ReadTranscript::Loading,
            _observer: observer,
        });
        self.sync_highlights(cx);
        self.record_read(store, cx);
        cx.notify();
    }

    fn thread_store(&mut self, thread: ThreadId, cx: &mut Context<Self>) -> Entity<ThreadStore> {
        if let Some(store) = self.stores.get(&thread) {
            return store.clone();
        }
        let host = Arc::clone(&self.host);
        let parent = self
            .sidebar
            .read(cx)
            .listed_thread(thread)
            .filter(|row| row.kind == Some(ChildKind::Subagent))
            .and_then(|row| row.parent);
        let store = cx.new(|cx| ThreadStore::new(host, thread, parent, cx));
        self.store_events.insert(
            thread,
            cx.subscribe(
                &store,
                |this, store, event: &ThreadStoreEvent, cx| match event {
                    ThreadStoreEvent::Forked => this.open_forks(&store, cx),
                    ThreadStoreEvent::ForkFailed => {
                        let thread = store.read(cx).thread();
                        this.sidebar
                            .update(cx, |sidebar, cx| sidebar.select(thread, cx));
                    }
                    ThreadStoreEvent::ArchiveRequested => {
                        let thread = store.read(cx).thread();
                        this.sidebar
                            .update(cx, |sidebar, cx| sidebar.archive_thread(thread, cx));
                    }
                    ThreadStoreEvent::Open(thread) => {
                        let origin = store.read(cx).thread();
                        if this
                            .thread
                            .as_ref()
                            .is_some_and(|open| open.row.id == origin)
                        {
                            let thread = *thread;
                            this.sidebar
                                .update(cx, |sidebar, cx| sidebar.open_linked_thread(thread, cx));
                        }
                    }
                },
            ),
        );
        self.stores.insert(thread, store.clone());
        store
    }

    /// Opens the forks a store made, once the sidebar lists them (#142). The fork's store follows
    /// the turn its first prompt opened.
    fn open_forks(&mut self, store: &Entity<ThreadStore>, cx: &mut Context<Self>) {
        while let Some(forked) = store.update(cx, |store, _| store.take_fork()) {
            let thread = forked.thread;
            let fork = self.thread_store(thread, cx);
            if let Some((handle, prompt)) = forked.turn {
                fork.update(cx, |fork, cx| fork.adopt(handle, prompt, cx));
            }
            if let Some((prompt, error)) = forked.failure {
                fork.update(cx, |fork, cx| fork.restore_fork_prompt(prompt, &error, cx));
            }
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.open_when_listed(thread, cx));
        }
    }

    fn refresh_thread(&mut self, sidebar: Entity<Sidebar>, cx: &mut Context<Self>) {
        let Some(open) = &mut self.thread else { return };
        let Some(row) = sidebar.read(cx).listed_thread(open.row.id).cloned() else {
            self.thread = None;
            self.sync_highlights(cx);
            cx.notify();
            return;
        };
        // The sidebar also polls SQLite for turns that run outside this process.
        let store = open.view.read(cx).store().clone();
        let external_write =
            row.mutation_version != open.row.mutation_version && !store.read(cx).is_running();
        if row.status != open.row.status
            || row.waiting_on != open.row.waiting_on
            || row.times != open.row.times
            || row.unread && !open.row.unread
            || external_write
        {
            store.update(cx, ThreadStore::reload);
        }
        let title_changed = row.title != open.row.title;
        open.row = row;
        if title_changed {
            cx.notify();
        }
    }

    fn render_sidebar_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let inbox_open = self.inbox_open;
        let icon = |id: &'static str, name: IconName| {
            IconButton::new(id, name)
                .icon_size(IconSize::Small)
                .icon_color(Color::Muted)
        };
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .pl(px(TRAFFIC_LIGHTS_WIDTH))
            .pr_2()
            .justify_between()
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                h_flex()
                    .gap_1()
                    .child(
                        icon("toggle-sidebar", IconName::ThreadsSidebarLeftOpen).on_click(
                            cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)),
                        ),
                    )
                    // The command palette comes with M6c.
                    .child(icon("open-command-palette", IconName::MagnifyingGlass).disabled(true)),
            )
            .child(
                h_flex()
                    .gap_1()
                    // The thread history comes with a later ticket of M6a.
                    .child(icon("thread-list-history", IconName::Clock).disabled(true))
                    .child(
                        div().debug_selector(|| "inbox-trigger".to_owned()).child(
                            icon("inbox-trigger", IconName::Envelope)
                                .toggle_state(inbox_open)
                                .tooltip(ui::Tooltip::text("Inbox"))
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    cx.stop_propagation();
                                    // Outside dismissal can run earlier during the same mouse-up.
                                    this.set_inbox_open(!inbox_open, window, cx);
                                })),
                        ),
                    ),
            )
    }

    fn render_content_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .px_3()
            .gap_2()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .when(!self.sidebar_open, |this| {
                this.pl(px(TRAFFIC_LIGHTS_WIDTH)).child(
                    div().debug_selector(|| "reopen-sidebar".to_owned()).child(
                        IconButton::new("reopen-sidebar", IconName::ThreadsSidebarLeftClosed)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .on_click(
                                cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx)),
                            ),
                    ),
                )
            })
            .when_some(self.subagent_parent(), |this, parent| {
                this.child(parent_navigation(parent, cx))
            })
            .when_some(self.open_thread_title(), |this, title| {
                this.child(Label::new(title.to_owned()).color(Color::Muted).truncate())
            })
            .child(div().flex_1())
            .when_some(
                // A thread without a project has nothing to merge (L42), and Merge hides where
                // Start Review does (#160): the reference's `can_start_review_or_land` leaves out
                // reviews, merge threads and subagents.
                self.thread.as_ref().filter(|open| {
                    !open.row.without_project
                        && matches!(open.row.kind, None | Some(ChildKind::Plain))
                }),
                |this, open| this.child(crate::thread_view::merge_button(&open.view, cx)),
            )
            .when(!self.drawer.open, |this| {
                this.child(drawer_toggle(false, cx))
            })
    }

    /// The parent of the open thread when it is a subagent's (#169), for the way back.
    fn subagent_parent(&self) -> Option<ThreadId> {
        self.thread
            .as_ref()
            .filter(|open| open.row.kind == Some(ChildKind::Subagent))
            .and_then(|open| open.row.parent)
    }

    /// The drawer's header, in the title bar's strip: the Highlights button on the left and the
    /// drawer's toggle on the right, as image 6, without a title.
    fn render_drawer_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let active = self.drawer.highlights;
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .px_2()
            .justify_between()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(
                div()
                    .debug_selector(|| "toggle-highlights-panel".to_owned())
                    .child(
                        IconButton::new("toggle-highlights-panel", IconName::TextSnippet)
                            .icon_size(IconSize::Small)
                            .icon_color(if active {
                                Color::Custom(color(style::ACTIVE_ICON))
                            } else {
                                Color::Muted
                            })
                            .toggle_state(active)
                            .tooltip(|_, cx| {
                                ui::Tooltip::with_meta(
                                    "Highlights",
                                    Some(&ToggleHighlightsPanel),
                                    HIGHLIGHTS_DESCRIPTION,
                                    cx,
                                )
                            })
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.toggle_highlights(window, cx);
                            })),
                    ),
            )
            .child(drawer_toggle(true, cx))
    }

    fn render_drawer(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "right-drawer".to_owned())
            .h_full()
            .w(px(DRAWER_WIDTH))
            .flex_none()
            .bg(color(style::CONTENT_BACKGROUND))
            .border_l_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(self.render_drawer_title_bar(cx))
            .when(self.drawer.highlights, |this| {
                this.child(div().flex_1().min_h_0().child(self.highlights.clone()))
            })
    }

    fn render_content(&self) -> AnyElement {
        match &self.thread {
            Some(open) => open.view.clone().into_any_element(),
            None => empty_state().into_any_element(),
        }
    }
}

/// The reference's `parent-thread-navigation`: the "←" before the title of a subagent's thread,
/// "Back to Parent Thread", which opens the parent (#169).
fn parent_navigation(parent: ThreadId, cx: &Context<TramaWindow>) -> impl IntoElement {
    div()
        .debug_selector(|| "parent-thread-navigation".to_owned())
        .child(
            IconButton::new("parent-thread-navigation", IconName::ArrowLeft)
                .icon_size(IconSize::Small)
                .icon_color(Color::Muted)
                .tooltip(ui::Tooltip::text(BACK_TO_PARENT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.open_linked_thread(parent, cx));
                })),
        )
}

/// The tooltip of the way back from a subagent's thread, as the reference.
pub const BACK_TO_PARENT: &str = "Back to Parent Thread";

/// The button that shows or hides the right-side drawer ("Toggle Right Sidebar").
fn drawer_toggle(open: bool, cx: &Context<TramaWindow>) -> impl IntoElement {
    let icon = if open {
        IconName::ThreadsSidebarRightOpen
    } else {
        IconName::ThreadsSidebarRightClosed
    };
    div()
        .debug_selector(|| "toggle-right-sidebar".to_owned())
        .child(
            IconButton::new("toggle-right-sidebar", icon)
                .icon_size(IconSize::Small)
                .icon_color(Color::Muted)
                .tooltip(ui::Tooltip::text("Toggle Right Sidebar"))
                .on_click(cx.listener(|this, _, _, cx| this.toggle_right_drawer(cx))),
        )
}

/// The center without an open thread: only the τ, faint, in the middle.
fn empty_state() -> impl IntoElement {
    div()
        .id("empty-state")
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(
            div()
                .debug_selector(|| "empty-state-logo".to_owned())
                // Up by half the title bar: the reference centers the logo on the whole window.
                .mb(px(TITLE_BAR_HEIGHT))
                .font_family(style::PROSE_FONT)
                .font_weight(FontWeight::LIGHT)
                .text_size(px(88.))
                .line_height(px(88.))
                .text_color(color(style::LOGO))
                .child("τ"),
        )
}

impl Render for TramaWindow {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.sidebar.read(cx).width();
        h_flex()
            .key_context("TramaWindow")
            .track_focus(&self.focus)
            .on_action(|_: &FocusNextControl, window, cx| window.focus_next(cx))
            .on_action(|_: &FocusPreviousControl, window, cx| window.focus_prev(cx))
            .on_action(
                cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)),
            )
            .on_action(cx.listener(|this, _: &ToggleInbox, window, cx| {
                this.toggle_inbox(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleRightSidebar, _, cx| {
                this.toggle_right_drawer(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHighlightsPanel, window, cx| {
                this.toggle_highlights(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ResetForkIntroduction, _, cx| {
                let settings = this.host.runtime().instance().settings();
                crate::thread_view::set_fork_introduction(&settings, false, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                user_menu::open(UserMenuItem::Settings, &this.host, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenKeymap, _, cx| {
                user_menu::open(UserMenuItem::Keymap, &this.host, cx);
            }))
            .on_action(cx.listener(|this, _: &NewEmptyThread, _, cx| {
                this.sidebar.update(cx, Sidebar::new_thread_without_project);
            }))
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .text_color(color(style::TEXT))
            .font_family(style::PROSE_FONT)
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedSidebar>, _, cx| {
                    let width = f32::from(event.event.position.x);
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.resize(width, cx));
                }),
            )
            .on_drop(cx.listener(|this, _: &DraggedSidebar, _, cx| {
                this.sidebar.read(cx).finish_resize();
            }))
            .when(self.sidebar_open, |this| {
                this.child(
                    v_flex()
                        .debug_selector(|| "sidebar".to_owned())
                        .relative()
                        .h_full()
                        .w(px(width))
                        .flex_none()
                        .bg(color(style::SIDEBAR_BACKGROUND))
                        .border_r_1()
                        .border_color(color(style::BORDER_VARIANT))
                        .child(self.render_sidebar_title_bar(cx))
                        .child(div().flex_1().min_h_0().child(self.sidebar.clone()))
                        .when(self.inbox_open, |this| {
                            this.child(
                                gpui::deferred(
                                    gpui::anchored()
                                        .position(gpui::point(
                                            px(width - 36.),
                                            px(TITLE_BAR_HEIGHT + 2.),
                                        ))
                                        .child(self.inbox.clone()),
                                )
                                .with_priority(1),
                            )
                        })
                        .child(
                            div()
                                .id("sidebar-resize-handle")
                                .debug_selector(|| "sidebar-resize-handle".to_owned())
                                .absolute()
                                .top_0()
                                .right(px(-3.))
                                .w(px(6.))
                                .h_full()
                                .cursor_col_resize()
                                .on_drag(DraggedSidebar, |dragged, _, _, cx| {
                                    cx.stop_propagation();
                                    cx.new(|_| *dragged)
                                }),
                        ),
                )
            })
            .child(
                v_flex()
                    .h_full()
                    .flex_1()
                    .min_w_0()
                    .child(self.render_content_title_bar(cx))
                    .child(div().flex_1().min_h_0().child(self.render_content())),
            )
            .when(self.drawer.open, |this| this.child(self.render_drawer(cx)))
    }
}
