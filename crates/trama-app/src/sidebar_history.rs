//! The History view of the sidebar (#217, `m6-reference-shell.md` §6): the clock of the title bar
//! and ⌘Y (`ToggleThreadHistory`) replace the lists with the person's threads grouped by time.
//!
//! The view has two filters on top, as the reference's `history-project-filter`, "Filter History
//! by Project", whose menu lists "All Projects" and each project, and `history-archive-filter`,
//! "Show Archived Threads", which lists only the archived threads. Each is kept in
//! `thread_list.history_project` and `thread_list.history_archived_only`. The empty states are the
//! reference's: "No history for this project", "No archived threads" and "No threads yet".

use gpui::{FocusHandle, KeyBinding, ScrollHandle};
use trama_core::{ThreadId, WorkspaceId};
use ui::prelude::*;
use ui::{ButtonLike, ContextMenu, IconButton, PopoverMenu, PopoverMenuHandle, Tooltip};

use super::{NO_THREADS_WITH_TAGS, ROW_HEIGHT, Row, Sidebar};
use crate::{
    RenameThread, ShareThread, ToggleThreadBookmarked, ToggleThreadPinned, ToggleThreadUnread,
    secondary,
};

#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "GPUI's actions! derives PartialEq only"
)]
mod actions {
    gpui::actions!(
        trama_app,
        [
            /// Shows or hides the sidebar's thread history view (#217).
            ToggleThreadHistory,
            ActivateNextThread,
            ActivatePreviousThread,
        ]
    );
}
pub use actions::ToggleThreadHistory;
pub use actions::{ActivateNextThread, ActivatePreviousThread};

/// The keys of the open thread that the thread's menu shows (#215), as the reference's: ⇧⌘S
/// shares it (`rkb:1562`; grayed until the server, L137), F2 renames it (only the reference's menu
/// shows it), ⌥⌘P pins it (`rkb:3957`), ⌘D bookmarks it (`rkb:3961`) and ⇧⌘U marks it read or
/// unread (`rkb:1789`). Pin and bookmark yield to the focused terminal.
pub fn thread_bindings() -> [KeyBinding; 5] {
    let window = Some("TramaWindow");
    let outside_terminal = Some("TramaWindow && !InlineTerminal");
    [
        KeyBinding::new(
            secondary("cmd-shift-s", "ctrl-shift-s"),
            ShareThread,
            window,
        ),
        KeyBinding::new("f2", RenameThread, window),
        KeyBinding::new(
            secondary("cmd-alt-p", "ctrl-alt-p"),
            ToggleThreadPinned,
            outside_terminal,
        ),
        KeyBinding::new(
            secondary("cmd-d", "ctrl-d"),
            ToggleThreadBookmarked,
            outside_terminal,
        ),
        KeyBinding::new(
            secondary("cmd-shift-u", "ctrl-shift-u"),
            ToggleThreadUnread,
            window,
        ),
    ]
}

pub fn history_bindings() -> [KeyBinding; 5] {
    let sidebar = Some("TramaWindow && !FileViewer");
    let thread = Some("ThreadView && !FileViewer");
    [
        KeyBinding::new(
            secondary("cmd-y", "ctrl-y"),
            ToggleThreadHistory,
            Some("TramaWindow"),
        ),
        KeyBinding::new(
            secondary("alt-cmd-right", "ctrl-alt-right"),
            ActivateNextThread,
            sidebar,
        ),
        KeyBinding::new(
            secondary("alt-cmd-left", "ctrl-alt-left"),
            ActivatePreviousThread,
            sidebar,
        ),
        KeyBinding::new(secondary("cmd-}", "ctrl-}"), ActivateNextThread, thread),
        KeyBinding::new(secondary("cmd-{", "ctrl-{"), ActivatePreviousThread, thread),
    ]
}

/// What the project filter says while no project is chosen, as the reference.
pub const ALL_PROJECTS: &str = "All Projects";
/// The tooltip of the project filter.
pub const FILTER_HISTORY_BY_PROJECT: &str = "Filter History by Project";
/// The tooltip of the archive filter.
pub const SHOW_ARCHIVED_THREADS: &str = "Show Archived Threads";
/// What the History says when the chosen project has no thread.
pub const NO_HISTORY_FOR_PROJECT: &str = "No history for this project";
/// What the History says when "Show Archived Threads" is on and nothing is archived.
pub const NO_ARCHIVED_THREADS: &str = "No archived threads";
/// What the sidebar says when the person has no thread at all.
pub const NO_THREADS_YET: &str = "No threads yet";
const UNKNOWN_PROJECT: &str = "Unknown Project";

pub(super) struct History {
    open: bool,
    pub(super) focus: FocusHandle,
    pub(super) scroll: ScrollHandle,
    project_menu: PopoverMenuHandle<ContextMenu>,
}

impl History {
    pub(super) fn new(cx: &App) -> Self {
        Self {
            open: false,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            project_menu: PopoverMenuHandle::default(),
        }
    }
}

impl Sidebar {
    /// Whether the History view replaces the lists.
    pub const fn history_open(&self) -> bool {
        self.history.open
    }

    pub(crate) fn history_contains_focus(&self, window: &Window, cx: &App) -> bool {
        self.history.focus.contains_focused(window, cx)
    }

    pub(crate) fn close_history_project_menu(&self, cx: &mut App) {
        self.history.project_menu.hide(cx);
    }

    /// Shows the History view, or the lists again.
    pub fn set_history_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.history.open == open {
            return;
        }
        self.history.open = open;
        self.header_menu = None;
        self.thread_menu = None;
        self.project_menu = None;
        self.close_history_project_menu(cx);
        self.add_project_menu.hide(cx);
        cx.notify();
    }

    /// Lists only the project's threads in the History, or all of them with `None`, and keeps the
    /// choice.
    pub fn set_history_project(&mut self, project: Option<WorkspaceId>, cx: &mut Context<Self>) {
        self.close_history_project_menu(cx);
        self.apply_history_project(project, cx);
    }

    fn apply_history_project(&mut self, project: Option<WorkspaceId>, cx: &mut Context<Self>) {
        self.history.scroll.scroll_to_item(0);
        self.settings.set_history_project(project);
        cx.notify();
    }

    /// Lists only the archived threads in the History, or all of them, and keeps the choice.
    pub fn toggle_history_archived_only(&mut self, cx: &mut Context<Self>) {
        self.history.scroll.scroll_to_item(0);
        let archived_only = !self.settings.list.history_archived_only;
        self.settings.set_history_archived_only(archived_only);
        cx.notify();
    }

    /// Opens or closes the menu of the project filter.
    pub fn toggle_history_project_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let menu = self.history.project_menu.clone();
        window.defer(cx, move |window, cx| menu.toggle(window, cx));
    }

    /// Whether the menu of the project filter is open.
    pub fn history_project_menu_open(&self) -> bool {
        self.history.project_menu.is_deployed()
    }

    /// The shortcuts follow visible rows, including archived threads, and reveal the new selection.
    pub(crate) fn activate_adjacent_history_row(&mut self, forward: bool, cx: &mut Context<Self>) {
        let rows: Vec<(usize, ThreadId)> = self
            .rows()
            .into_iter()
            .enumerate()
            .filter_map(|(index, row)| match row {
                Row::Thread { row, .. } => Some((index, row.id)),
                _ => None,
            })
            .collect();
        let current = rows
            .iter()
            .position(|&(_, thread)| self.selected == Some(thread));
        let target = match (current, forward) {
            (Some(index), true) => rows.get(index + 1).or_else(|| rows.first()),
            (Some(index), false) => index
                .checked_sub(1)
                .and_then(|index| rows.get(index))
                .or_else(|| rows.last()),
            (None, true) => rows.first(),
            (None, false) => rows.last(),
        };
        if let Some(&(index, thread)) = target {
            self.history.scroll.scroll_to_item(index);
            self.select(thread, cx);
        }
    }

    /// The reason the list is empty, in the reference's order.
    pub fn history_empty_message(&self) -> &'static str {
        let list = &self.settings.list;
        if !list.active_tags(&self.data).is_empty() {
            NO_THREADS_WITH_TAGS
        } else if self.history_open() && list.history_archived_only {
            NO_ARCHIVED_THREADS
        } else if self.history_open() && list.history_project.is_some() {
            NO_HISTORY_FOR_PROJECT
        } else {
            NO_THREADS_YET
        }
    }

    fn history_project_label(&self, chosen: Option<WorkspaceId>) -> String {
        match chosen {
            None => ALL_PROJECTS.to_owned(),
            Some(chosen) => self
                .data
                .projects
                .iter()
                .find(|project| project.id == chosen)
                .map_or_else(
                    || UNKNOWN_PROJECT.to_owned(),
                    |project| self.project_label(project.id, project.name.clone()),
                ),
        }
    }

    pub(super) fn render_history_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let chosen = self.settings.list.history_project;
        let title = self.history_project_label(chosen);
        let sidebar = cx.weak_entity();
        let trigger = ButtonLike::new("history-project-filter")
            .style(ButtonStyle::Transparent)
            .size(ButtonSize::Compact)
            .full_width()
            .tab_index(0_isize)
            .aria_label(FILTER_HISTORY_BY_PROJECT)
            .aria_value(title.clone())
            .aria_expanded(self.history_project_menu_open())
            .child(
                Icon::new(IconName::Folder)
                    .size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_left()
                    .child(Label::new(title).truncate()),
            )
            .child(
                Icon::new(IconName::ChevronDown)
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
            );
        h_flex()
            .id("history-header")
            .debug_selector(|| "history-header".to_owned())
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px_1()
            .gap_1()
            .child(
                div()
                    .debug_selector(|| "history-project-filter".to_owned())
                    .flex_1()
                    .min_w_0()
                    .child(
                        PopoverMenu::new("history-project-menu")
                            .anchor(gpui::Anchor::TopLeft)
                            .attach(gpui::Anchor::BottomLeft)
                            .offset(gpui::point(px(0.), px(2.)))
                            .full_width(true)
                            .with_handle(self.history.project_menu.clone())
                            .menu(move |window, cx| {
                                let sidebar = sidebar.clone();
                                Some(ContextMenu::build(window, cx, move |menu, _, cx| {
                                    if let Some(sidebar) = sidebar.upgrade() {
                                        sidebar.read(cx).build_history_project_menu(menu, &sidebar)
                                    } else {
                                        menu
                                    }
                                }))
                            })
                            .trigger_with_tooltip(
                                trigger,
                                Tooltip::text(FILTER_HISTORY_BY_PROJECT),
                            ),
                    ),
            )
            .child(
                div()
                    .debug_selector(|| "history-archive-filter".to_owned())
                    .child(
                        IconButton::new("history-archive-filter", IconName::Archive)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .tab_index(0_isize)
                            .aria_label(SHOW_ARCHIVED_THREADS)
                            .toggle_state(self.settings.list.history_archived_only)
                            .tooltip(Tooltip::text(SHOW_ARCHIVED_THREADS))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.toggle_history_archived_only(cx);
                            })),
                    ),
            )
    }

    fn build_history_project_menu(
        &self,
        menu: ContextMenu,
        sidebar: &gpui::Entity<Self>,
    ) -> ContextMenu {
        let chosen = self.settings.list.history_project;
        let choices = std::iter::once((None, ALL_PROJECTS.to_owned())).chain(
            self.data.projects.iter().map(|project| {
                (
                    Some(project.id),
                    self.project_label(project.id, project.name.clone()),
                )
            }),
        );
        choices.fold(
            menu.fixed_width(px(220.).into()),
            |menu, (project, label)| {
                let sidebar = sidebar.downgrade();
                let id = project.map_or_else(
                    || "history-project-all".to_owned(),
                    |id| format!("history-project-{id}"),
                );
                let checked = chosen == project;
                menu.custom_entry(
                    move |_, _| project_option(&id, label.clone(), checked),
                    move |_, cx| {
                        sidebar
                            .update(cx, |sidebar, cx| {
                                sidebar.apply_history_project(project, cx);
                            })
                            .ok();
                    },
                )
            },
        )
    }
}

fn project_option(id: &str, label: String, checked: bool) -> AnyElement {
    let selector = if checked {
        format!("{id}-checked")
    } else {
        id.to_owned()
    };
    h_flex()
        .id(SharedString::from(id.to_owned()))
        .debug_selector(move || selector)
        .w_full()
        .gap_2()
        .justify_between()
        .child(Label::new(label).size(LabelSize::Small).truncate())
        .when(checked, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .size(IconSize::XSmall)
                    .color(Color::Accent),
            )
        })
        .into_any_element()
}
