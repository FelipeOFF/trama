//! The main window (images 2 and 3).
//!
//! The sidebar on the left, with the traffic lights in its title bar, the open thread in the
//! middle, or the τ when no thread is open, the file pane with the thread's open files in tabs
//! (#200), and the right-side drawer, with one of its three panels at a time (L152): Project, the
//! file tree (#199), Changes and Highlights (#149).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use gpui::{DragMoveEvent, Entity, FocusHandle, Focusable as _, FontWeight, Subscription};
use trama_core::{MutationVersion, ThreadId, TurnId};
use trama_runtime::ChildKind;
use ui::prelude::*;

use crate::account::AccountProvider;
use crate::changes_panel::{ChangesPanel, OpenChangeEvent};
use crate::command_palette::{self, CommandPalette, PaletteEvent};
use crate::composer::Draft;
use crate::file_pane::{FilePane, FilePaneEvent};
use crate::file_pane_state::{Checkouts, StoredState};
use crate::file_tab::FileRef;
use crate::highlights_panel::{HIGHLIGHTS_DESCRIPTION, HighlightsPanel};
use crate::host::Host;
use crate::inbox::{Inbox, InboxEvent};
use crate::llm_onboarding::{self, Completed, LlmOnboarding};
use crate::project_entry::EntryKind;
use crate::project_panel::{PROJECT_PANEL_DESCRIPTION, ProjectPanel, ProjectPanelEvent};
use crate::right_drawer::{RightDrawer, RightPanel};
use crate::sidebar::{Sidebar, SidebarEvent};
use crate::sidebar_data::ThreadRow;
use crate::style::{self, color};
use crate::subthread_tab::SubthreadTab;
use crate::thread_changes::ThreadChanges;
use crate::thread_store::{ThreadStore, ThreadStoreEvent, flatten};
use crate::thread_view::{CheckoutFileOpened, ThreadView};
use crate::user_menu::{self, UserMenuItem};
use crate::vim_mode;
use crate::{
    ArchiveThread, FocusNextControl, FocusPreviousControl, NewDirectory, NewEmptyThread, NewFile,
    NewThread, OpenKeymap, OpenProject, OpenSettings, ResetForkIntroduction, ToggleChangesPanel,
    ToggleCommandPalette, ToggleFileFinder, ToggleHighlightsPanel, ToggleInbox, ToggleProjectPanel,
    ToggleRightSidebar, ToggleSidebar,
};

#[path = "window_file_column.rs"]
mod window_file_column;
pub use window_file_column::SHOW_PANE;

/// How far below the window's top the command palette floats, as the reference's.
const PALETTE_TOP: f32 = 88.0;
/// The open command palette (#178), and where the focus goes back when it closes.
struct OpenPalette {
    view: Entity<CommandPalette>,
    previous_focus: Option<FocusHandle>,
    _events: Subscription,
}

/// The height of the title bars, as the reference: `max(1.75 rem, 34 px)`.
pub const TITLE_BAR_HEIGHT: f32 = 34.0;
/// Room left in the sidebar's title bar for the traffic lights.
const TRAFFIC_LIGHTS_WIDTH: f32 = 78.0;
/// The reference's description of the Changes panel's button.
pub const CHANGES_PANEL_DESCRIPTION: &str =
    "Shows or hides the changes panel, showing the review diff when opening it.";

/// What the person drags to resize the sidebar.
#[derive(Debug, Clone, Copy)]
pub struct DraggedSidebar;

impl Render for DraggedSidebar {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// What the person drags to resize the right-side drawer.
#[derive(Debug, Clone, Copy)]
pub struct DraggedDrawer;

impl Render for DraggedDrawer {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// The open thread: its title and its view.
struct OpenThread {
    row: ThreadRow,
    view: Entity<ThreadView>,
    read: ReadTranscript,
    /// The change count that the file pane already followed (#205).
    file_revisions_changed: Option<u64>,
    _observer: Subscription,
    _file_opened: Subscription,
}

#[derive(PartialEq, Eq)]
enum ReadTranscript {
    Loading,
    Through(Option<TurnId>),
}

#[derive(Default)]
struct FilePaneRestore {
    requested: Vec<(FileRef, Option<u32>)>,
    /// "Review Changes" asked while the kept tabs load (#206): the file to show, and the focus.
    review: Option<(Option<OpenChangeEvent>, bool)>,
    /// A rename ran during this read. Fetch the updated paths before opening its tabs.
    reload: bool,
    /// Subthreads asked to open in a tab while the kept tabs load (#210).
    subthreads: Vec<ThreadId>,
}

/// What the window knows of the subthreads in tabs (#210).
struct SubthreadTabs {
    /// The native window, where a subthread a store asks to open in a tab opens.
    window: gpui::AnyWindowHandle,
    /// The change count of each subthread in a tab the last time the sidebar read it, to read its
    /// transcript again when another process changes it.
    versions: HashMap<ThreadId, MutationVersion>,
}

impl SubthreadTabs {
    fn new(window: &Window) -> Self {
        Self {
            window: window.window_handle(),
            versions: HashMap::new(),
        }
    }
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
    /// While "Toggle Right Sidebar" asks whether the thread has changes, to choose a panel.
    choosing_panel: Option<gpui::Task<()>>,
    highlights: Entity<HighlightsPanel>,
    project: Entity<ProjectPanel>,
    /// The Changes panel of the drawer (#206), and the changes of each thread opened.
    changes_panel: Entity<ChangesPanel>,
    thread_changes: HashMap<ThreadId, Entity<ThreadChanges>>,
    visible_diff: Option<Entity<ThreadChanges>>,
    thread: Option<OpenThread>,
    /// The file pane of each thread opened, with the window's subscription to it (#200).
    file_panes: HashMap<ThreadId, (Entity<FilePane>, Subscription)>,
    /// The checkouts of each thread whose pane opened, which name its tabs' folders in what the
    /// thread keeps.
    thread_checkouts: HashMap<ThreadId, Checkouts>,
    /// Restores under way, with files requested while the saved pane loads.
    file_pane_restores: HashMap<ThreadId, FilePaneRestore>,
    /// The subthreads in tabs of the file panes (#210).
    subthread_tabs: SubthreadTabs,
    /// The drag of the divider between the thread and the file pane, while it lasts.
    thread_drag: Option<window_file_column::ThreadDrag>,
    stores: HashMap<ThreadId, Entity<ThreadStore>>,
    /// The window's subscription to the events of each store, such as a fork made (#142).
    store_events: HashMap<ThreadId, Subscription>,
    drafts: HashMap<ThreadId, Draft>,
    /// The name of the person of the account, for the card of the rail of messages (#171).
    person: SharedString,
    /// Whether the account lets the person mention people (L14): only with a handle.
    mention_users: bool,
    /// The command palette, while it is open (#178).
    palette: Option<OpenPalette>,
    /// The onboarding "Choose your LLM provider" (#214), while it covers the window.
    onboarding: Option<(Entity<LlmOnboarding>, Subscription)>,
    /// The files opened from the palette, the last first: its "Recent Files".
    recent_files: Vec<command_palette::File>,
    focus: FocusHandle,
    _subscription: Subscription,
    _sidebar_observer: Subscription,
    _inbox_events: Subscription,
    _project_events: Subscription,
    _changes_events: Subscription,
    _changes_open_file: Subscription,
    _changes_dismissed: Subscription,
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
        // The person's shortcuts (#180), and Vim before any composer opens, so it takes the
        // composer from the start (#154).
        crate::keymap::use_file(
            crate::keymap::path(&host.runtime().instance().settings()),
            cx,
        );
        vim_mode::follow(host.runtime().instance().settings(), cx);
        let person: SharedString = account.display_name().into();
        let mention_users = account.handle().is_some();
        let sidebar = cx.new(|cx| Sidebar::new(Arc::clone(&host), account, cx));
        let subscription = cx.subscribe_in(&sidebar, window, Self::on_sidebar_event);
        let sidebar_observer = cx.observe(&sidebar, Self::refresh_thread);
        let inbox = cx.new(|cx| Inbox::new(Arc::clone(&host), sidebar.clone(), cx));
        let inbox_events = cx.subscribe_in(&inbox, window, Self::on_inbox_event);
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let drawer = RightDrawer::load(host.runtime().instance().settings());
        let settings = host.runtime().instance().settings();
        let project = cx.new(|cx| ProjectPanel::new(settings, cx));
        let project_events =
            cx.subscribe_in(&project, window, |this, _, event, window, cx| match event {
                ProjectPanelEvent::Open(file) => this.open_file(
                    FileRef::local(file.root.clone(), file.path.clone()),
                    None,
                    window,
                    cx,
                ),
                ProjectPanelEvent::Renamed { root, from, to } => {
                    this.entry_renamed(root, from, to, window, cx);
                }
                ProjectPanelEvent::Deleted { root, path } => {
                    for (pane, _) in this.file_panes.values() {
                        let pane = pane.clone();
                        pane.update(cx, |pane, cx| pane.entry_deleted(root, path, cx));
                    }
                }
                ProjectPanelEvent::RevealInFileManager(path) => {
                    crate::project_panel::reveal_in_file_manager(path, cx);
                }
            });
        let changes_panel = cx.new(ChangesPanel::new);
        let changes_events = cx.subscribe_in(
            &changes_panel,
            window,
            |this, _, event: &OpenChangeEvent, window, cx| {
                this.review_changes(Some(event), true, window, cx);
            },
        );
        let changes_dismissed = cx.subscribe_in(
            &changes_panel,
            window,
            |this, _, _: &gpui::DismissEvent, window, cx| {
                let focus = this.thread_view().map_or_else(
                    || this.focus.clone(),
                    |view| view.read(cx).editor().focus_handle(cx),
                );
                window.focus(&focus, cx);
            },
        );
        let changes_open_file = cx.subscribe_in(
            &changes_panel,
            window,
            |this, _, file: &FileRef, window, cx| this.open_file(file.clone(), None, window, cx),
        );
        let this = Self {
            host,
            sidebar,
            sidebar_open: true,
            inbox,
            inbox_open: false,
            drawer,
            choosing_panel: None,
            highlights: cx.new(HighlightsPanel::new),
            project,
            changes_panel,
            thread_changes: HashMap::new(),
            visible_diff: None,
            thread: None,
            file_panes: HashMap::new(),
            file_pane_restores: HashMap::new(),
            subthread_tabs: SubthreadTabs::new(window),
            thread_checkouts: HashMap::new(),
            thread_drag: None,
            stores: HashMap::new(),
            store_events: HashMap::new(),
            drafts: HashMap::new(),
            person,
            mention_users,
            palette: None,
            onboarding: None,
            recent_files: Vec::new(),
            focus,
            _subscription: subscription,
            _sidebar_observer: sidebar_observer,
            _inbox_events: inbox_events,
            _project_events: project_events,
            _changes_events: changes_events,
            _changes_open_file: changes_open_file,
            _changes_dismissed: changes_dismissed,
        };
        this.sync_drawer(cx);
        this
    }

    /// Shows the onboarding "Choose your LLM provider" over the window (#214), unless it ended
    /// before, with a provider or "Set Up Later" (`onboarding.llm_provider_completed`).
    pub fn show_onboarding_on_first_open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.onboarding.is_some() {
            return;
        }
        let Some(onboarding) = llm_onboarding::open(Arc::clone(&self.host), cx) else {
            return;
        };
        let ended = cx.subscribe_in(&onboarding, window, |this, _, _: &Completed, window, cx| {
            this.onboarding = None;
            window.focus(&this.focus, cx);
            cx.notify();
        });
        window.focus(&onboarding.focus_handle(cx), cx);
        self.onboarding = Some((onboarding, ended));
        cx.notify();
    }

    /// The onboarding, while it covers the window.
    pub fn onboarding(&self) -> Option<&Entity<LlmOnboarding>> {
        self.onboarding.as_ref().map(|(view, _)| view)
    }

    /// Whether the onboarding covers the window.
    pub const fn onboarding_open(&self) -> bool {
        self.onboarding.is_some()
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

    /// The command palette, while it is open.
    pub fn command_palette(&self) -> Option<&Entity<CommandPalette>> {
        self.palette.as_ref().map(|open| &open.view)
    }

    /// Opens the command palette, or closes it (⌘K, ⌃K, ⇧⌘P and the sidebar's magnifying glass).
    pub fn toggle_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_some() {
            self.close_command_palette(window, cx);
            return;
        }
        self.set_inbox_open(false, window, cx);
        let previous_focus = window.focused(cx);
        let contents = self.palette_contents(window, cx);
        let host = Arc::clone(&self.host);
        let view = cx.new(|cx| CommandPalette::new(host, contents, window, cx));
        let events = cx.subscribe_in(&view, window, Self::on_palette_event);
        self.palette = Some(OpenPalette {
            view,
            previous_focus,
            _events: events,
        });
        cx.notify();
    }

    fn close_command_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(open) = self.palette.take() else {
            return;
        };
        let focus = open.previous_focus.unwrap_or_else(|| self.focus.clone());
        window.focus(&focus, cx);
        cx.notify();
    }

    /// What the palette lists now: the sidebar's threads, the commands and the recent files.
    fn palette_contents(&self, window: &Window, cx: &App) -> command_palette::Contents {
        let data = self.sidebar.read(cx).data();
        let thread = |row: &ThreadRow, project: Option<&str>| command_palette::Thread {
            id: row.id,
            title: row.title.clone(),
            project: project.map(str::to_owned),
            active_at: row.times.last_prompted.unwrap_or(row.times.created),
        };
        let threads = data
            .projects
            .iter()
            .flat_map(|project| {
                project
                    .threads
                    .iter()
                    .map(|row| thread(row, Some(&project.name)))
            })
            .chain(data.threads.iter().map(|row| thread(row, None)))
            .collect();
        let open = self.thread.as_ref().map(|open| open.row.id);
        command_palette::Contents {
            threads,
            commands: command_palette::commands(open.is_some(), |action| {
                ui::text_for_action(action, window, cx)
            }),
            recent_files: self
                .thread_view()
                .and_then(|view| view.read(cx).store().read(cx).place())
                .map_or_else(Vec::new, |place| {
                    self.recent_files
                        .iter()
                        .filter(|file| {
                            file.root == place.root
                                || place
                                    .terminal_members
                                    .iter()
                                    .any(|member| file.root == member.root)
                                || place.attached.iter().any(|member| file.root == member.root)
                        })
                        .cloned()
                        .collect()
                }),
            thread: open,
            model: self
                .thread
                .as_ref()
                .and_then(|open| open.view.read(cx).store().read(cx).next_model().cloned()),
        }
    }

    fn on_palette_event(
        &mut self,
        view: &Entity<CommandPalette>,
        event: &PaletteEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.command_palette() != Some(view) {
            return;
        }
        self.close_command_palette(window, cx);
        match event {
            PaletteEvent::Dismissed => {}
            PaletteEvent::OpenThread(thread) => {
                let thread = *thread;
                self.sidebar
                    .update(cx, |sidebar, cx| sidebar.open_linked_thread(thread, cx));
            }
            PaletteEvent::OpenFile(file) => self.open_file(
                FileRef::local(file.root.clone(), file.path.clone().into()),
                None,
                window,
                cx,
            ),
            PaletteEvent::Run(action) => {
                if command_palette::acts_on_thread_view(action.as_ref())
                    && let Some(view) = self.thread_view()
                {
                    let editor = view.read(cx).editor().focus_handle(cx);
                    window.focus(&editor, cx);
                }
                window.dispatch_action(action.boxed_clone(), cx);
            }
        }
    }

    /// Opens a file of a checkout in a tab of the open thread's file pane (#200), at the row,
    /// counted from zero; the Project panel's selection follows it (L153), and it stays first among
    /// the palette's recent files.
    fn open_file(
        &mut self,
        file: FileRef,
        row: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread) = self.thread.as_ref().map(|thread| thread.row.id) else {
            tracing::warn!(path = %file.path.display(), "a file opened without an open thread");
            return;
        };
        if let Some(pending) = self.file_pane_restores.get_mut(&thread) {
            pending.requested.push((file.clone(), row));
        } else {
            let pane = self.open_file_pane(thread, window, cx);
            pane.update(cx, |pane, cx| pane.open(file.clone(), row, window, cx));
            self.reveal_file_pane(window, cx);
        }
        if let Some(root) = file.root() {
            self.project
                .update(cx, |panel, cx| panel.reveal(root, &file.path, cx));
            self.remember_recent_file(command_palette::File {
                root: root.to_path_buf(),
                path: file.path.to_string_lossy().into_owned(),
            });
        }
        cx.notify();
    }

    /// Opens the subthread in a tab of the open thread's file pane (#210, L150), or activates the
    /// tab that has it: its whole view, with its transcript and composer, which follows its turns.
    fn open_subthread_tab(&mut self, child: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.thread.as_ref().map(|open| open.row.id) else {
            return;
        };
        if let Some(pending) = self.file_pane_restores.get_mut(&thread) {
            pending.subthreads.push(child);
            return;
        }
        let pane = self.open_file_pane(thread, window, cx);
        let store = self.thread_store(child, cx);
        let settings = self.host.runtime().instance().settings();
        let (person, mention_users) = (self.person.clone(), self.mention_users);
        let row = self.sidebar.read(cx).data().any_thread(child).cloned();
        let title: SharedString = row
            .as_ref()
            .map_or(crate::transcript::UNTITLED_SUBAGENT, |row| {
                row.title.as_str()
            })
            .to_owned()
            .into();
        let tab = pane.update(cx, |pane, cx| {
            pane.reveal();
            pane.open_subthread(
                child,
                |window, cx| {
                    let view = cx.new(|cx| {
                        let mut view = ThreadView::new(store, settings, window, cx);
                        view.set_person(person);
                        view.set_mention_users(mention_users);
                        view
                    });
                    cx.new(|cx| SubthreadTab::new(child, view, title, cx))
                },
                window,
                cx,
            )
        });
        if let Some(row) = &row {
            tab.update(cx, |tab, cx| tab.follow_row(row, cx));
            self.subthread_tabs
                .versions
                .insert(child, row.mutation_version);
        }
        self.reveal_file_pane(window, cx);
        cx.notify();
    }

    /// "Back to Parent Thread" in a subthread's tab, as the reference's: a parent that is itself a
    /// subagent opens in a tab, another one as the primary thread, which takes the focus.
    fn open_parent(&mut self, parent: ThreadId, window: &mut Window, cx: &mut Context<Self>) {
        let primary = self.thread.as_ref().map(|open| open.row.id);
        let subagent = self
            .sidebar
            .read(cx)
            .data()
            .any_thread(parent)
            .is_some_and(|row| row.kind.is_some_and(ChildKind::is_subagent));
        if primary == Some(parent) {
            if let Some(view) = self.thread_view() {
                let focus = view.read(cx).editor().focus_handle(cx);
                window.focus(&focus, cx);
            }
        } else if subagent {
            self.open_subthread_tab(parent, window, cx);
        } else {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.open_linked_thread(parent, cx));
        }
    }

    /// Whether the window shows the thread: as the main one, or in a tab of its file pane.
    fn shows_thread(&self, thread: ThreadId, cx: &App) -> bool {
        self.thread.as_ref().is_some_and(|open| {
            open.row.id == thread
                || self.file_panes.get(&open.row.id).is_some_and(|(pane, _)| {
                    pane.read(cx)
                        .subthread_tabs()
                        .any(|tab| tab.read(cx).thread() == thread)
                })
        })
    }

    /// The subthreads in a tab of any file pane, whose stores the window keeps.
    fn subthreads_in_tabs(&self, cx: &App) -> std::collections::HashSet<ThreadId> {
        self.file_panes
            .values()
            .flat_map(|(pane, _)| pane.read(cx).subthread_tabs())
            .map(|tab| tab.read(cx).thread())
            .collect()
    }

    /// The subthreads in the tabs of the open thread's pane follow the sidebar: their titles, and
    /// a change by another process, which the store's own events do not see.
    fn refresh_subthread_tabs(&mut self, cx: &mut Context<Self>) {
        let Some(thread) = self.thread.as_ref().map(|open| open.row.id) else {
            return;
        };
        let Some((pane, _)) = self.file_panes.get(&thread) else {
            return;
        };
        let tabs: Vec<_> = pane.read(cx).subthread_tabs().cloned().collect();
        for tab in tabs {
            let child = tab.read(cx).thread();
            let Some(row) = self.sidebar.read(cx).data().any_thread(child).cloned() else {
                continue;
            };
            tab.update(cx, |tab, cx| tab.follow_row(&row, cx));
            let seen = self
                .subthread_tabs
                .versions
                .insert(child, row.mutation_version);
            if seen.is_some_and(|seen| seen != row.mutation_version)
                && let Some(store) = self.stores.get(&child)
                && !store.read(cx).is_running()
            {
                store.update(cx, ThreadStore::reload);
            }
        }
    }

    /// The thread's file pane, made on first use.
    fn open_file_pane(
        &mut self,
        thread: ThreadId,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Entity<FilePane> {
        if let Some((pane, _)) = self.file_panes.get(&thread) {
            return pane.clone();
        }
        let settings = self.host.runtime().instance().settings();
        let workspace = self
            .thread_checkouts
            .get(&thread)
            .and_then(|known| known.workspace_root.clone());
        let files = crate::turn_files::TurnFiles::new(thread, Arc::clone(&self.host));
        let view = self
            .thread
            .as_ref()
            .filter(|open| open.row.id == thread)
            .map(|open| open.view.clone());
        let pane = cx.new(|cx| {
            let mut pane = FilePane::new(settings, workspace, cx);
            pane.set_turn_files(files);
            if let Some(view) = &view {
                pane.set_comment_view(view, cx);
            }
            pane
        });
        let events = cx.subscribe_in(
            &pane,
            window,
            move |this, pane, event, window, cx| match event {
                FilePaneEvent::Emptied => {
                    let focus = this.thread_view().map_or_else(
                        || this.focus.clone(),
                        |view| view.read(cx).editor().focus_handle(cx),
                    );
                    window.focus(&focus, cx);
                    cx.notify();
                }
                FilePaneEvent::Changed => {
                    this.keep_file_pane(thread, pane, None, cx);
                    cx.notify();
                }
                FilePaneEvent::OpenFile { file, row } => {
                    this.open_file(file.clone(), *row, window, cx);
                }
                FilePaneEvent::OpenAsPrimary(child) => {
                    let child = *child;
                    pane.update(cx, |pane, cx| pane.close_subthread(child, window, cx));
                    this.sidebar
                        .update(cx, |sidebar, cx| sidebar.open_linked_thread(child, cx));
                }
                FilePaneEvent::OpenParent(parent) => this.open_parent(*parent, window, cx),
            },
        );
        self.file_panes.insert(thread, (pane.clone(), events));
        pane
    }

    /// Keeps what the thread's file pane shows, with the thread's width beside it, so it comes
    /// back when the thread opens again, also after a restart (#201); nothing to keep drops it.
    fn keep_file_pane(
        &mut self,
        thread: ThreadId,
        pane: &Entity<FilePane>,
        previous: Option<&str>,
        cx: &Context<Self>,
    ) {
        let pane = pane.read(cx);
        let checkouts = self.thread_checkouts.entry(thread).or_default();
        if let Some(place) = self
            .stores
            .get(&thread)
            .and_then(|store| store.read(cx).place())
        {
            checkouts.remember(place.checkout, &place.root);
            for project in &place.attached {
                checkouts.remember(project.checkout, &project.root);
            }
            for member in &place.terminal_members {
                checkouts.remember(member.checkout, &member.root);
            }
        }
        let state = StoredState {
            layout: pane.stored(checkouts, cx),
            thread_width: pane.thread_width(),
        };
        let state = (!state.is_empty()).then(|| state.encode()).transpose();
        let state = match state {
            Ok(state) => state,
            Err(error) => {
                tracing::warn!(%thread, %error, "the file pane's state could not be encoded");
                return;
            }
        };
        if previous.is_some() && state.as_deref() == previous {
            return;
        }
        let write = self.host.runtime().set_file_pane_state(thread, state);
        cx.background_spawn(async move {
            if let Err(error) = write.await {
                tracing::warn!(%thread, %error, "the file pane's state could not be kept");
            }
        })
        .detach();
    }

    /// Opens again the file pane the thread kept, the first time the thread opens in the window,
    /// with the thread's checkouts that name its tabs' folders.
    fn restore_file_pane(&mut self, thread: ThreadId, window: &Window, cx: &Context<Self>) {
        if self.file_panes.contains_key(&thread) || self.file_pane_restores.contains_key(&thread) {
            return;
        }
        self.file_pane_restores
            .insert(thread, FilePaneRestore::default());
        self.read_file_pane(thread, window, cx);
    }

    fn read_file_pane(&self, thread: ThreadId, window: &Window, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let read = self.host.spawn(async move {
            let state = runtime.file_pane_state(thread).await?;
            let checkouts = thread_checkouts(&runtime, thread).await?;
            Ok::<_, trama_runtime::RuntimeError>((state, checkouts))
        });
        cx.spawn_in(window, async move |this, cx| {
            let (saved, checkouts) = match flatten(read.await) {
                Ok(read) => read,
                Err(error) => {
                    tracing::warn!(%thread, %error, "the file pane's state could not be read");
                    (None, Checkouts::default())
                }
            };
            let state = saved.as_deref().and_then(StoredState::decode);
            this.update_in(cx, |this, window, cx| {
                let Some(restore) = this.file_pane_restores.get_mut(&thread) else {
                    return;
                };
                if std::mem::take(&mut restore.reload) {
                    this.read_file_pane(thread, window, cx);
                    return;
                }
                this.thread_checkouts.insert(thread, checkouts.clone());
                let restore = this.file_pane_restores.remove(&thread).unwrap_or_default();
                let pending = restore.requested;
                if let Some((file, focus)) = restore.review
                    && this
                        .thread
                        .as_ref()
                        .is_some_and(|open| open.row.id == thread)
                {
                    let restored = state.is_some() || !pending.is_empty();
                    if restored {
                        cx.defer_in(window, move |this, window, cx| {
                            this.review_changes(file.as_ref(), focus, window, cx);
                        });
                    } else {
                        this.review_changes(file.as_ref(), focus, window, cx);
                        return;
                    }
                }
                let subthreads = restore.subthreads;
                if state.is_none() && pending.is_empty() {
                    for child in subthreads {
                        this.open_subthread_tab(child, window, cx);
                    }
                    return;
                }
                let open = this
                    .thread
                    .as_ref()
                    .is_some_and(|open| open.row.id == thread);
                let pane = this.open_file_pane(thread, window, cx);
                let opened_files = !pending.is_empty();
                pane.update(cx, |pane, cx| {
                    if let Some(state) = &state {
                        pane.restore_thread_width(state.thread_width);
                        if let Some(layout) = &state.layout {
                            pane.restore(layout, &checkouts, window, cx);
                        }
                    }
                    for (file, row) in pending {
                        pane.reveal();
                        pane.open_tab(file, row, open, window, cx);
                    }
                });
                if open && opened_files {
                    this.reveal_file_pane(window, cx);
                }
                if !opened_files {
                    this.keep_file_pane(thread, &pane, saved.as_deref(), cx);
                }
                for child in subthreads {
                    this.open_subthread_tab(child, window, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn entry_renamed(
        &mut self,
        root: &Path,
        from: &Path,
        to: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let (checkout, old, new) = (root.to_path_buf(), from.to_path_buf(), to.to_path_buf());
        let write =
            self.host
                .runtime()
                .rewrite_file_pane_states(checkout.clone(), move |json, ids| {
                    let mut state = StoredState::decode(json)?;
                    if !state.follow_rename(ids, &checkout, &old, &new) {
                        return None;
                    }
                    state
                        .encode()
                        .inspect_err(
                            |error| tracing::warn!(%error, "file pane state encoding failed"),
                        )
                        .ok()
                });
        cx.background_spawn(async move {
            if let Err(error) = write.await {
                tracing::warn!(%error, "the renamed paths in the file panes could not be kept");
            }
        })
        .detach();
        for restore in self.file_pane_restores.values_mut() {
            restore.reload = true;
            for (file, _) in &mut restore.requested {
                if file
                    .root()
                    .is_some_and(|folder| crate::project_panel::same_folder(folder, root))
                    && let Ok(rest) = file.path.strip_prefix(from)
                {
                    file.path = to.join(rest);
                }
            }
        }
        for (pane, _) in self.file_panes.values() {
            pane.update(cx, |pane, cx| {
                pane.entry_renamed(root, from, to, window, cx);
            });
        }
    }

    /// The file pane of the open thread, if a file opened in it.
    pub fn file_pane(&self) -> Option<&Entity<FilePane>> {
        let thread = self.thread.as_ref()?.row.id;
        self.file_panes.get(&thread).map(|(pane, _)| pane)
    }

    /// The open thread's file pane when it contains tabs, including while folded.
    fn nonempty_file_pane(&self, cx: &App) -> Option<&Entity<FilePane>> {
        self.file_pane().filter(|pane| !pane.read(cx).is_empty())
    }

    /// "Go to File": the command palette, on its files.
    fn toggle_file_finder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.palette.is_none() {
            self.toggle_command_palette(window, cx);
        }
        if let Some(palette) = self.command_palette().cloned() {
            palette.update(cx, |palette, cx| {
                palette.set_scope(command_palette::Scope::Files, window, cx);
            });
        }
    }

    /// Keeps the file first among the palette's recent files.
    pub fn remember_recent_file(&mut self, file: command_palette::File) {
        self.recent_files.retain(|kept| *kept != file);
        self.recent_files.insert(0, file);
        self.recent_files
            .truncate(command_palette::rows::RECENT_FILES_SHOWN);
    }

    /// A link of the transcript to a file: it opens in a tab, or in one that says why it cannot.
    fn open_transcript_file(
        &mut self,
        event: &CheckoutFileOpened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_file(event.file.clone(), event.row, window, cx);
    }

    /// "New Thread" (⌘N): a new thread in the open thread's project, or one without a project.
    fn new_thread(&self, cx: &mut Context<Self>) {
        let project = self.thread.as_ref().and_then(|open| {
            self.sidebar
                .read(cx)
                .data()
                .projects
                .iter()
                .find(|project| project.threads.iter().any(|row| row.id == open.row.id))
                .map(|project| project.id)
        });
        self.sidebar.update(cx, |sidebar, cx| match project {
            Some(project) => sidebar.new_thread_in(project, cx),
            None => sidebar.new_thread_without_project(cx),
        });
    }

    /// "Add Project" (⌘O): asks the system for a folder and adds it as a project.
    fn open_project(&self, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        let host = Arc::clone(&self.host);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            let runtime = host.runtime().clone();
            let opened = host.spawn(async move { runtime.open_workspace(dir).await });
            match opened.await {
                Ok(Ok(_)) => {}
                Ok(Err(error)) => tracing::warn!(%error, "the project could not be added"),
                Err(error) => tracing::warn!(%error, "adding the project stopped"),
            }
            this.update(cx, |this, cx| {
                this.sidebar.update(cx, Sidebar::reload);
            })
            .ok();
        })
        .detach();
    }

    /// "Archive Thread" (⌘W): archives the open thread.
    fn archive_open_thread(&self, cx: &mut Context<Self>) {
        if let Some(open) = &self.thread {
            let thread = open.row.id;
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.archive_thread(thread, cx));
        }
    }

    /// Reads the open thread's file revisions again when a turn records its base (#205).
    fn refresh_file_revisions(
        &mut self,
        thread: ThreadId,
        file_revisions_changed: u64,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = &mut self.thread else { return };
        if open.file_revisions_changed == Some(file_revisions_changed) {
            return;
        }
        open.file_revisions_changed = Some(file_revisions_changed);
        if let Some((pane, _)) = self.file_panes.get(&thread) {
            pane.update(cx, |pane, cx| pane.refresh_recorded(cx));
        }
        if let Some(changes) = self.thread_changes.get(&thread) {
            changes.update(cx, ThreadChanges::reload);
        }
    }

    /// Acknowledges the visible transcript, through the last finished turn it includes.
    fn record_read(
        &mut self,
        store: Entity<ThreadStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let store = store.read(cx);
        let thread = store.thread();
        let highlights_empty = store.highlights_loaded() && store.highlights().is_empty();
        let seen = store.last_finished();
        let loaded = store.loaded();
        let file_revisions_changed = store.file_revisions_changed();
        if self.thread.as_ref().map(|open| open.row.id) != Some(thread) {
            return;
        }
        self.refresh_file_revisions(thread, file_revisions_changed, cx);
        self.refresh_highlights_availability(highlights_empty, window, cx);
        let Some(open) = &mut self.thread else { return };
        if !loaded || open.read == ReadTranscript::Through(seen) {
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

    fn refresh_highlights_availability(
        &mut self,
        empty: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if empty && self.drawer.dismiss_highlights() {
            if self
                .highlights
                .focus_handle(cx)
                .contains_focused(window, cx)
            {
                window.focus(&self.focus, cx);
            }
            self.sync_drawer(cx);
        } else if self.drawer.visible_panel() == Some(RightPanel::Highlights) {
            cx.notify();
        }
    }

    /// Whether the right-side drawer shows.
    pub const fn right_drawer_open(&self) -> bool {
        self.drawer.is_open()
    }

    /// The panel the drawer shows, if it shows one.
    pub fn right_panel(&self) -> Option<RightPanel> {
        self.drawer.visible_panel()
    }

    /// Whether the drawer shows the Highlights panel.
    pub fn highlights_open(&self) -> bool {
        self.right_panel() == Some(RightPanel::Highlights)
    }

    /// The width of the drawer, in pixels.
    pub const fn right_drawer_width(&self) -> f32 {
        self.drawer.width()
    }

    /// The Highlights panel of the drawer.
    pub const fn highlights_panel(&self) -> &Entity<HighlightsPanel> {
        &self.highlights
    }

    /// The Project panel of the drawer.
    pub const fn project_panel(&self) -> &Entity<ProjectPanel> {
        &self.project
    }

    /// "Toggle Right Sidebar": hides the drawer, or shows it with its panel. Without a panel
    /// chosen, it first asks whether the open thread has changes, to show the Changes panel when
    /// it has and the Project panel when it has not (L152).
    pub fn toggle_right_drawer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.choosing_panel.take().is_some() {
            return;
        }
        if !self.has_highlights(cx) {
            self.drawer.dismiss_highlights();
        }
        let thread = self.thread.as_ref().map(|open| open.row.id);
        let (true, Some(thread)) = (self.drawer.needs_choice(), thread) else {
            self.finish_drawer_toggle(false, window, cx);
            return;
        };
        let runtime = self.host.runtime().clone();
        let checkout = self.drawer_checkout(cx).map(std::path::Path::to_path_buf);
        // The diff against the thread's base, as the reference's
        // `selected_live_set_has_changes` (L155): the one it kept (L199) when the changes have not
        // read it yet.
        let changes = self.changes_of(thread, cx).read(cx);
        let (knows_base, compared) = (changes.knows_base(), changes.base().clone());
        let base = compared.clone();
        let asked = self.host.spawn(async move {
            let base = if knows_base {
                base
            } else {
                runtime.thread_diff_base(thread).await?.unwrap_or(base)
            };
            let has_changes = runtime.thread_has_changes(thread, &base).await?;
            Ok::<_, trama_runtime::RuntimeError>((base, has_changes))
        });
        self.choosing_panel = Some(cx.spawn_in(window, async move |this, cx| {
            let (resolved, has_changes) = match asked.await {
                Ok(Ok((resolved, has_changes))) => (Some(resolved), has_changes),
                Ok(Err(error)) => {
                    tracing::warn!(%thread, %error, "whether the thread has changes is unknown");
                    (None, false)
                }
                Err(error) => {
                    tracing::warn!(%thread, %error, "asking whether the thread has changes stopped");
                    (None, false)
                }
            };
            this.update_in(cx, |this, window, cx| {
                this.choosing_panel = None;
                let changes = this.changes_of(thread, cx).read(cx);
                // Once the changes read the kept base, it is the one to have compared with.
                let expected = match (&resolved, changes.knows_base()) {
                    (Some(resolved), true) => resolved,
                    _ => &compared,
                };
                let base_moved = changes.base() != expected;
                if this.thread.as_ref().map(|open| open.row.id) != Some(thread)
                    || checkout.as_deref() != this.drawer_checkout(cx)
                    || base_moved
                {
                    this.toggle_right_drawer(window, cx);
                    return;
                }
                this.finish_drawer_toggle(has_changes, window, cx);
            })
            .ok();
        }));
    }

    fn finish_drawer_toggle(
        &mut self,
        has_changes: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let previous = self.drawer.visible_panel();
        self.drawer.toggle(has_changes);
        self.sync_drawer(cx);
        if previous != Some(RightPanel::Changes)
            && self.drawer.visible_panel() == Some(RightPanel::Changes)
        {
            self.review_changes(None, false, window, cx);
        }
    }

    fn drawer_checkout<'a>(&'a self, cx: &'a App) -> Option<&'a std::path::Path> {
        let view = self.thread_view()?.read(cx);
        let place = view.store().read(cx).place()?;
        Some(&place.root)
    }

    /// A panel's button: shows the panel in the drawer, or hides the drawer when it shows the
    /// panel. The Highlights panel opens only on a thread with highlights (L152). A panel shown
    /// takes the focus, so its keys work (#160); a panel hidden gives it back to the window.
    pub fn toggle_right_panel(
        &mut self,
        panel: RightPanel,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if panel == RightPanel::Highlights
            && self.drawer.visible_panel() != Some(panel)
            && !self.has_highlights(cx)
        {
            return;
        }
        self.choosing_panel = None;
        self.drawer.toggle_panel(panel);
        self.sync_drawer(cx);
        match self.drawer.visible_panel() {
            Some(RightPanel::Highlights) => window.focus(&self.highlights.focus_handle(cx), cx),
            Some(RightPanel::Project) => window.focus(&self.project.focus_handle(cx), cx),
            Some(RightPanel::Changes) => {
                // As the reference's `ToggleChangesPanel`, opening the panel shows the review
                // diff too.
                self.review_changes(None, false, window, cx);
                window.focus(&self.changes_panel.focus_handle(cx), cx);
            }
            None => window.focus(&self.focus, cx),
        }
    }

    /// New File and New Folder away from the tree, as the File menu's (#163): the Project panel
    /// shows, and its field names the entry in the selected folder.
    fn new_project_entry(&mut self, kind: EntryKind, window: &mut Window, cx: &mut Context<Self>) {
        if self.thread.is_none() {
            return;
        }
        if self.drawer.visible_panel() != Some(RightPanel::Project) {
            self.toggle_right_panel(RightPanel::Project, window, cx);
        }
        self.project
            .update(cx, |panel, cx| panel.start_new(kind, window, cx));
    }

    /// Shows or hides the Highlights panel.
    pub fn toggle_highlights(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.toggle_right_panel(RightPanel::Highlights, window, cx);
    }

    /// Whether the open thread has highlights.
    fn has_highlights(&self, cx: &App) -> bool {
        self.thread_view()
            .is_some_and(|view| !view.read(cx).store().read(cx).highlights().is_empty())
    }

    fn shows_drawer(&self, cx: &App) -> bool {
        self.drawer.is_open()
            && (self.drawer.visible_panel() != Some(RightPanel::Highlights)
                || self.has_highlights(cx))
    }

    /// Tells the Project panel whether it shows, so it follows the disk only then.
    fn sync_drawer(&self, cx: &mut Context<Self>) {
        let visible = self.drawer.visible_panel() == Some(RightPanel::Project);
        self.project
            .update(cx, |panel, cx| panel.set_visible(visible, cx));
        cx.notify();
    }

    fn sync_changes_visibility(
        &mut self,
        drawer_shown: bool,
        pane: Option<&Entity<FilePane>>,
        cx: &mut Context<Self>,
    ) {
        let visible = drawer_shown && self.drawer.visible_panel() == Some(RightPanel::Changes);
        self.changes_panel
            .update(cx, |panel, cx| panel.set_visible(visible, cx));
        let next = pane
            .and_then(|pane| pane.read(cx).visible_diff())
            .map(|tab| tab.read(cx).changes().clone());
        if self.visible_diff == next {
            return;
        }
        if let Some(next) = &next {
            next.update(cx, |changes, cx| changes.set_showing(true, cx));
        }
        if let Some(previous) = std::mem::replace(&mut self.visible_diff, next) {
            previous.update(cx, |changes, cx| changes.set_showing(false, cx));
        }
    }

    fn layout_file_pane(
        &mut self,
        surfaces: crate::right_side_layout::Surfaces,
        cx: &mut Context<Self>,
    ) -> Option<Entity<FilePane>> {
        let pane = self
            .nonempty_file_pane(cx)
            .cloned()
            .filter(|_| surfaces.file_pane);
        let drawer_shown = surfaces.drawer_width.is_some();
        self.sync_changes_visibility(drawer_shown, pane.as_ref(), cx);
        if let Some(pane) = &pane {
            pane.update(cx, |pane, _| pane.set_drawer_toggle(!drawer_shown));
        }
        pane
    }

    /// The changes of the thread (#206), made on first use. The first diff waits for the
    /// thread's base (L199).
    fn changes_of(&mut self, thread: ThreadId, cx: &mut Context<Self>) -> Entity<ThreadChanges> {
        if let Some(changes) = self.thread_changes.get(&thread) {
            return changes.clone();
        }
        let host = Arc::clone(&self.host);
        let changes = cx.new(|_| ThreadChanges::new(thread, host));
        self.thread_changes.insert(thread, changes.clone());
        changes
    }

    /// The Changes panel of the drawer.
    pub const fn changes_panel(&self) -> &Entity<ChangesPanel> {
        &self.changes_panel
    }

    /// The changes of the open thread, once the window made them.
    pub fn open_thread_changes(&self) -> Option<&Entity<ThreadChanges>> {
        let thread = self.thread.as_ref()?.row.id;
        self.thread_changes.get(&thread)
    }

    /// "Review Changes": opens or activates the open thread's diff tab in its file pane, at the
    /// file when one is given, as the reference's `ReviewChanges`.
    pub fn review_changes(
        &mut self,
        file: Option<&OpenChangeEvent>,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(thread) = self.thread.as_ref().map(|open| open.row.id) else {
            return;
        };
        if let Some(pending) = self.file_pane_restores.get_mut(&thread) {
            // The kept tabs come first; the diff opens over them.
            pending.review = Some((file.cloned(), focus));
            return;
        }
        let changes = self.changes_of(thread, cx);
        let pane = self.open_file_pane(thread, window, cx);
        let diff = pane.update(cx, |pane, cx| {
            pane.reveal();
            pane.open_diff(&changes, focus, window, cx)
        });
        if let Some(file) = file {
            diff.update(cx, |diff, cx| diff.reveal(file.checkout, &file.path, cx));
        }
        self.reveal_file_pane(window, cx);
        cx.notify();
    }

    /// Points the Highlights and the Project panels at the open thread.
    fn sync_highlights(&mut self, cx: &mut Context<Self>) {
        let view = self.thread_view().cloned();
        let store = view.as_ref().map(|view| view.read(cx).store().clone());
        self.highlights
            .update(cx, |panel, cx| panel.set_view(view, cx));
        self.project
            .update(cx, |panel, cx| panel.set_store(store, cx));
        let thread = self.thread.as_ref().map(|open| open.row.id);
        let changes = thread.map(|thread| self.changes_of(thread, cx));
        self.changes_panel
            .update(cx, |panel, cx| panel.set_changes(changes, cx));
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
            open.view.update(cx, |view, _| view.deactivate());
        }
        let host = Arc::clone(&self.host);
        let settings = host.runtime().instance().settings();
        let in_tabs = self.subthreads_in_tabs(cx);
        self.stores.retain(|id, store| {
            let store = store.read(cx);
            *id == thread
                || in_tabs.contains(id)
                || store.is_busy()
                || store.comment_draft_is_busy()
                || store.terminals().read(cx).is_active(cx)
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
        store.update(cx, ThreadStore::reopen_comment_draft);
        let observer = cx.observe_in(&store, window, Self::record_read);
        let file_opened = cx.subscribe_in(&view, window, |this, _, event, window, cx| {
            this.open_transcript_file(event, window, cx);
        });
        self.thread_drag = None;
        self.thread = Some(OpenThread {
            row,
            view,
            read: ReadTranscript::Loading,
            file_revisions_changed: None,
            _observer: observer,
            _file_opened: file_opened,
        });
        self.sync_highlights(cx);
        self.record_read(store, window, cx);
        if let (Some((pane, _)), Some(open)) = (self.file_panes.get(&thread), &self.thread) {
            let view = open.view.clone();
            pane.update(cx, |pane, cx| pane.set_comment_view(&view, cx));
        }
        self.restore_file_pane(thread, window, cx);
        self.exclude_trama_dir(thread);
        cx.notify();
    }

    /// Keeps the checkout's `.git/info/exclude` as `git.ignore_trama_dir` says (L154), away from
    /// the window's thread.
    fn exclude_trama_dir(&self, thread: ThreadId) {
        let runtime = self.host.runtime().clone();
        drop(self.host.spawn(async move {
            if let Err(error) = runtime.exclude_trama_dir(thread).await {
                tracing::warn!(%thread, %error, "the checkout's exclude file was not updated");
            }
        }));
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
                        if this.shows_thread(origin, cx) {
                            let thread = *thread;
                            this.sidebar
                                .update(cx, |sidebar, cx| sidebar.open_linked_thread(thread, cx));
                        }
                    }
                    ThreadStoreEvent::OpenInTab(thread) => {
                        let origin = store.read(cx).thread();
                        if this.shows_thread(origin, cx) {
                            let (thread, handle) = (*thread, this.subthread_tabs.window);
                            let this = cx.entity().downgrade();
                            cx.defer(move |cx| {
                                handle
                                    .update(cx, |_, window, cx| {
                                        this.update(cx, |this, cx| {
                                            this.open_subthread_tab(thread, window, cx);
                                        })
                                    })
                                    .ok();
                            });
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
        self.refresh_subthread_tabs(cx);
        let Some(open) = &mut self.thread else { return };
        let sidebar = sidebar.read(cx);
        let Some(row) = sidebar.listed_thread(open.row.id).cloned() else {
            open.view.update(cx, |view, _| view.deactivate());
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
        } else if store.read(cx).native_queue_changed(sidebar.data()) {
            store.update(cx, |store, cx| store.reload_natives(cx));
        }
        let title_changed = row.title != open.row.title;
        open.row = row;
        if title_changed {
            cx.notify();
        }
    }

    fn render_sidebar_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let inbox_open = self.inbox_open;
        let palette_open = self.palette.is_some();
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
                    // The command palette (#178), whose toggle stays lit while it is open.
                    .child(
                        div()
                            .debug_selector(|| "open-command-palette".to_owned())
                            .child(
                                icon("open-command-palette", IconName::MagnifyingGlass)
                                    .toggle_state(palette_open)
                                    .tooltip(|_, cx| {
                                        ui::Tooltip::for_action(
                                            "Command Palette",
                                            &ToggleCommandPalette,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        cx.stop_propagation();
                                        // The click outside may have closed it on mouse down.
                                        if palette_open {
                                            this.close_command_palette(window, cx);
                                        } else if this.palette.is_none() {
                                            this.toggle_command_palette(window, cx);
                                        }
                                    })),
                            ),
                    ),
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

    /// The thread's column: its title bar and the thread, as wide as the person dragged the
    /// divider beside the file pane, or sharing the room with it.
    fn render_thread_column(&self, width: Option<f32>, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .debug_selector(|| "thread-column".to_owned())
            .h_full()
            .map(|this| match width {
                Some(width) => this.flex_none().w(px(width)),
                None => this.flex_1(),
            })
            .min_w_0()
            .child(self.render_content_title_bar(cx))
            .child(div().flex_1().min_h_0().child(self.render_content(cx)))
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
            .when_some(self.stoppable_subagent(), |this, (child, view)| {
                this.child(stop_subagent_header(child, view))
            })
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
            .when(
                !self.shows_drawer(cx)
                    && self
                        .nonempty_file_pane(cx)
                        .is_none_or(|pane| pane.read(cx).is_folded()),
                |this| this.child(drawer_toggle(false, cx)),
            )
    }

    /// The open thread when it is a native subagent that runs or waits for a slot, which its
    /// header can stop (L114), with its view.
    fn stoppable_subagent(&self) -> Option<(ThreadId, Entity<ThreadView>)> {
        self.thread
            .as_ref()
            .filter(|open| {
                open.row.kind == Some(ChildKind::NativeSubagent)
                    && (open.row.progress == trama_runtime::Progress::Queued
                        || open.row.status == trama_core::ThreadStatus::Running)
            })
            .map(|open| (open.row.id, open.view.clone()))
    }

    /// The parent of the open thread when it is a subagent's (#169, #184), for the way back.
    fn subagent_parent(&self) -> Option<ThreadId> {
        self.thread
            .as_ref()
            .filter(|open| open.row.kind.is_some_and(ChildKind::is_subagent))
            .and_then(|open| open.row.parent)
    }

    /// The drawer's header, in the title bar's strip, as the reference's: the Highlights button
    /// on the left; the Changes and Project buttons and the drawer's toggle on the right, the
    /// button of the panel shown in blue.
    fn render_drawer_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let shown = self.drawer.visible_panel();
        h_flex()
            .h(px(TITLE_BAR_HEIGHT))
            .flex_none()
            .px_2()
            .justify_between()
            .bg(color(style::TITLE_BAR_BACKGROUND))
            .border_b_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(panel_button(
                RightPanel::Highlights,
                shown,
                PanelButton {
                    id: "toggle-highlights-panel",
                    icon: IconName::TextSnippet,
                    title: "Highlights",
                    action: &ToggleHighlightsPanel,
                    description: HIGHLIGHTS_DESCRIPTION,
                },
                cx,
            ))
            .child(
                h_flex()
                    .gap_1()
                    .child(panel_button(
                        RightPanel::Changes,
                        shown,
                        PanelButton {
                            id: "toggle-changes-panel",
                            icon: IconName::Diff,
                            title: "Toggle Changes Panel",
                            action: &ToggleChangesPanel,
                            description: CHANGES_PANEL_DESCRIPTION,
                        },
                        cx,
                    ))
                    .child(panel_button(
                        RightPanel::Project,
                        shown,
                        PanelButton {
                            id: "toggle-project-panel",
                            icon: IconName::ListTree,
                            title: "Toggle Project Panel",
                            action: &ToggleProjectPanel,
                            description: PROJECT_PANEL_DESCRIPTION,
                        },
                        cx,
                    ))
                    .child(drawer_toggle(true, cx)),
            )
    }

    fn render_drawer(&self, width: f32, cx: &Context<Self>) -> impl IntoElement {
        let panel = match self.drawer.visible_panel() {
            Some(RightPanel::Highlights) => Some(self.highlights.clone().into_any_element()),
            Some(RightPanel::Project) => Some(self.project.clone().into_any_element()),
            Some(RightPanel::Changes) => Some(self.changes_panel.clone().into_any_element()),
            None => None,
        };
        v_flex()
            .debug_selector(|| "right-drawer".to_owned())
            .relative()
            .h_full()
            .w(px(width))
            .flex_none()
            .bg(color(style::CONTENT_BACKGROUND))
            .border_l_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(self.render_drawer_title_bar(cx))
            .children(panel.map(|panel| div().flex_1().min_h_0().child(panel)))
            .child(
                div()
                    .id("project-panel-resize-handle")
                    .debug_selector(|| "project-panel-resize-handle".to_owned())
                    .absolute()
                    .top_0()
                    .left(px(-3.))
                    .w(px(6.))
                    .h_full()
                    .cursor_col_resize()
                    .on_drag(DraggedDrawer, |dragged, _, _, cx| {
                        cx.stop_propagation();
                        cx.new(|_| *dragged)
                    }),
            )
    }

    fn render_content(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(open) = &self.thread {
            return open.view.clone().into_any_element();
        }
        let sidebar = self.sidebar.read(cx);
        let no_project = sidebar.loaded() && sidebar.data().projects.is_empty();
        empty_state(no_project, cx).into_any_element()
    }
}

impl TramaWindow {
    /// The drawer's toggles, and the drag of its edge: the drawer follows it, and keeps its width
    /// on the drop.
    fn drawer_handlers(element: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        element
            .on_action(cx.listener(|this, _: &ToggleRightSidebar, window, cx| {
                this.toggle_right_drawer(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleHighlightsPanel, window, cx| {
                this.toggle_right_panel(RightPanel::Highlights, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleProjectPanel, window, cx| {
                this.toggle_right_panel(RightPanel::Project, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleChangesPanel, window, cx| {
                this.toggle_right_panel(RightPanel::Changes, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewFile, window, cx| {
                this.new_project_entry(EntryKind::File, window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewDirectory, window, cx| {
                this.new_project_entry(EntryKind::Folder, window, cx);
            }))
            .on_drag_move(
                cx.listener(|this, event: &DragMoveEvent<DraggedDrawer>, window, cx| {
                    let right = f32::from(window.viewport_size().width);
                    this.drawer
                        .resize(right - f32::from(event.event.position.x));
                    cx.notify();
                }),
            )
            .capture_any_mouse_up(cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| {
                if event.button == gpui::MouseButton::Left {
                    this.finish_drawer_resize(cx);
                }
            }))
            .on_mouse_up_out(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.finish_drawer_resize(cx)),
            )
    }

    fn finish_drawer_resize(&mut self, cx: &mut Context<Self>) {
        if self.drawer.finish_resize() {
            self.sync_drawer(cx);
        }
    }

    /// The window's commands: the account menu's, the new threads, and the command palette's
    /// toggle and quick actions (#178), which work with the palette closed too.
    fn window_actions(element: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        element
            .on_action(
                cx.listener(|this, action: &crate::ActivatePane, window, cx| {
                    if let Some(pane) = this.nonempty_file_pane(cx).cloned() {
                        this.reveal_file_pane(window, cx);
                        pane.update(cx, |pane, cx| pane.activate_pane_at(action.0, window, cx));
                    }
                }),
            )
            .on_action(cx.listener(|this, _: &ResetForkIntroduction, _, cx| {
                let settings = this.host.runtime().instance().settings();
                crate::thread_view::set_fork_introduction(&settings, false, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                user_menu::open(UserMenuItem::Settings, &this.host, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::OpenSettingsFile, _, cx| {
                user_menu::open_settings_file(&this.host, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenKeymap, _, cx| {
                user_menu::open(UserMenuItem::Keymap, &this.host, cx);
            }))
            .on_action(cx.listener(|this, _: &NewEmptyThread, _, cx| {
                this.sidebar.update(cx, Sidebar::new_thread_without_project);
            }))
            .on_action(cx.listener(|this, _: &ToggleCommandPalette, window, cx| {
                this.toggle_command_palette(window, cx);
            }))
            .on_action(cx.listener(|this, _: &NewThread, _, cx| this.new_thread(cx)))
            .on_action(cx.listener(|this, _: &OpenProject, _, cx| this.open_project(cx)))
            .on_action(cx.listener(|this, _: &ArchiveThread, _, cx| {
                this.archive_open_thread(cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleFileFinder, window, cx| {
                this.toggle_file_finder(window, cx);
            }))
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

/// "Stop Subagent" in the header of a native subagent's thread (L114), as the reference's
/// `subagent-header-controls`: it stops the child as the card in its parent does.
fn stop_subagent_header(child: ThreadId, view: Entity<ThreadView>) -> impl IntoElement {
    div()
        .debug_selector(|| "subagent-header-controls".to_owned())
        .child(
            div()
                .debug_selector(move || format!("stop-subagent-header-{child}"))
                .child(
                    Button::new("stop-subagent-header", crate::thread_view::STOP_SUBAGENT)
                        .size(ButtonSize::Compact)
                        .start_icon(Icon::new(IconName::Stop).size(IconSize::XSmall))
                        .on_click(move |_, _, cx| {
                            let key = crate::transcript::SubagentKey::Thread(child);
                            view.update(cx, |view, cx| view.stop_subagent(key, cx));
                        }),
                ),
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
                .on_click(cx.listener(|this, _, window, cx| this.toggle_right_drawer(window, cx))),
        )
}

/// What a panel's button of the drawer's header shows.
struct PanelButton {
    id: &'static str,
    icon: IconName,
    title: &'static str,
    action: &'static dyn gpui::Action,
    description: &'static str,
}

/// A panel's button: blue while its panel shows.
fn panel_button(
    panel: RightPanel,
    shown: Option<RightPanel>,
    button: PanelButton,
    cx: &Context<TramaWindow>,
) -> impl IntoElement {
    let active = shown == Some(panel);
    let PanelButton {
        id,
        icon,
        title,
        action,
        description,
    } = button;
    div().debug_selector(move || id.to_owned()).child(
        IconButton::new(id, icon)
            .icon_size(IconSize::Small)
            .icon_color(if active {
                Color::Custom(color(style::ACTIVE_ICON))
            } else {
                Color::Muted
            })
            .toggle_state(active)
            .tooltip(move |_, cx| ui::Tooltip::with_meta(title, Some(action), description, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggle_right_panel(panel, window, cx);
            })),
    )
}

/// The reference's action that adds a project from a folder of the machine.
pub const OPEN_GIT_PROJECT: &str = "Open Git Project";

/// The center without an open thread: only the τ, faint, in the middle; with no project yet, as on
/// the first opening, "Open Git Project" under it (#214, B17 of #164).
fn empty_state(no_project: bool, cx: &Context<TramaWindow>) -> impl IntoElement {
    v_flex()
        .id("empty-state")
        .size_full()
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
        .when(no_project, |this| {
            this.child(
                div()
                    .debug_selector(|| "empty-state-open-git-project".to_owned())
                    .mt_4()
                    .child(
                        Button::new("empty-state-open-git-project", OPEN_GIT_PROJECT)
                            .start_icon(
                                Icon::new(IconName::FolderOpen)
                                    .size(IconSize::Small)
                                    .color(Color::Muted),
                            )
                            .on_click(cx.listener(|this, _, _, cx| this.open_project(cx))),
                    ),
            )
        })
}

impl TramaWindow {
    /// The command palette, while it is open, floating over the window.
    fn render_palette(&self, window: &Window) -> Option<impl IntoElement> {
        self.palette.as_ref().map(|open| {
            // Centered on the window, as the reference's.
            let left = (f32::from(window.viewport_size().width) - command_palette::WIDTH) / 2.;
            gpui::deferred(
                gpui::anchored()
                    .position(gpui::point(px(left.max(0.)), px(PALETTE_TOP)))
                    .child(open.view.clone()),
            )
            .with_priority(2)
        })
    }
}

impl Render for TramaWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some((onboarding, _)) = &self.onboarding {
            let onboarding = onboarding.clone();
            self.sync_changes_visibility(false, None, cx);
            return h_flex()
                .size_full()
                .text_color(color(style::TEXT))
                .font_family(style::PROSE_FONT)
                .child(onboarding);
        }
        let width = self.sidebar.read(cx).width();
        let side = self.right_side(window, cx);
        let file_pane = self.layout_file_pane(side.surfaces, cx);
        let palette = self.render_palette(window);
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
            .map(|this| Self::window_actions(this, cx))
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
            .map(|this| Self::thread_divider_handlers(this, cx))
            .map(|this| Self::drawer_handlers(this, cx))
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
            .when(!side.zoomed, |this| {
                this.child(self.render_thread_column(side.thread_width, cx))
            })
            .children(file_pane.map(|pane| Self::render_file_column(pane, cx)))
            .when(side.rail, |this| this.child(Self::render_rail(cx)))
            .when_some(side.surfaces.drawer_width, |this, width| {
                this.child(self.render_drawer(width, cx))
            })
            .children(palette)
    }
}

/// The thread's checkouts, by id and folder: its own, the attached projects' and the members of
/// virtual workspaces.
async fn thread_checkouts(
    runtime: &trama_runtime::Runtime,
    thread: ThreadId,
) -> Result<Checkouts, trama_runtime::RuntimeError> {
    let own = runtime.thread_checkout(thread).await?;
    let projects = runtime.terminal_projects(thread).await?;
    let mut checkouts = vec![(own.id, own.root)];
    checkouts.extend(
        projects
            .attached
            .into_iter()
            .chain(projects.virtual_members)
            .map(|member| (member.checkout, member.root)),
    );
    let workspace = runtime.thread_workspace_root(thread).await?;
    Ok(Checkouts {
        entries: checkouts,
        workspace_root: workspace,
    })
}
