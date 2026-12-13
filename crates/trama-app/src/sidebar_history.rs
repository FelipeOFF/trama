//! The History view of the sidebar (#217, `m6-reference-shell.md` §6): the clock of the title bar
//! and ⌘Y (`ToggleThreadHistory`) replace the lists with the person's threads grouped by time.
//!
//! The view has two filters on top, as the reference's `history-project-filter`, "Filter History
//! by Project", whose menu lists "All Projects" and each project, and `history-archive-filter`,
//! "Show Archived Threads", which lists only the archived threads. Each is kept in
//! `thread_list.history_project` and `thread_list.history_archived_only`. The empty states are the
//! reference's: "No history for this project", "No archived threads" and "No threads yet".

use gpui::{ClickEvent, Stateful, anchored, deferred};
use trama_core::WorkspaceId;
use ui::prelude::*;
use ui::{IconButton, Tooltip};

use super::context_menu::panel;
use super::{HeaderMenu, ROW_HEIGHT, Sidebar};
use crate::style::{self, color};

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
/// What the History says when the person has no thread at all.
pub const NO_THREADS_YET: &str = "No threads yet";
/// What the project filter says when the chosen project is gone.
const UNKNOWN_PROJECT: &str = "Unknown Project";
/// How tall a long list of projects grows before it scrolls.
const PROJECT_LIST_HEIGHT: f32 = 240.;

impl Sidebar {
    /// Whether the History view replaces the lists.
    pub const fn history_open(&self) -> bool {
        self.history
    }

    /// Shows the History view, or the lists again.
    pub fn set_history_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.history == open {
            return;
        }
        self.history = open;
        self.header_menu = None;
        self.thread_menu = None;
        self.project_menu = None;
        cx.notify();
    }

    /// Lists only the project's threads in the History, or all of them with `None`, and keeps the
    /// choice.
    pub fn set_history_project(&mut self, project: Option<WorkspaceId>, cx: &mut Context<Self>) {
        self.header_menu = None;
        self.settings.set_history_project(project);
        cx.notify();
    }

    /// Lists only the archived threads in the History, or all of them, and keeps the choice.
    pub fn toggle_history_archived_only(&mut self, cx: &mut Context<Self>) {
        let archived_only = !self.settings.list.history_archived_only;
        self.settings.set_history_archived_only(archived_only);
        cx.notify();
    }

    /// Opens or closes the menu of the project filter.
    pub fn toggle_history_project_menu(&mut self, cx: &mut Context<Self>) {
        self.header_menu =
            (!self.history_project_menu_open()).then_some(HeaderMenu::HistoryProject);
        cx.notify();
    }

    /// Whether the menu of the project filter is open.
    pub fn history_project_menu_open(&self) -> bool {
        self.header_menu == Some(HeaderMenu::HistoryProject)
    }

    /// What the History says while it lists nothing, as the reference's `rebuild_threads`: the tag
    /// filter first, then "Show Archived Threads", then the chosen project.
    pub fn history_empty_message(&self) -> &'static str {
        let list = &self.settings.list;
        if !list.active_tags(&self.data).is_empty() {
            crate::sidebar::NO_THREADS_WITH_TAGS
        } else if list.history_archived_only {
            NO_ARCHIVED_THREADS
        } else if list.history_project.is_some() {
            NO_HISTORY_FOR_PROJECT
        } else {
            NO_THREADS_YET
        }
    }

    /// The name on the project filter: "All Projects", or the project's name.
    fn history_project_label(&self) -> String {
        match self.settings.list.history_project {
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

    /// The two filters on top of the History.
    pub(super) fn render_history_header(&self, cx: &Context<Self>) -> impl IntoElement {
        let list = &self.settings.list;
        let menu_open = self.history_project_menu_open();
        h_flex()
            .id("history-header")
            .debug_selector(|| "history-header".to_owned())
            .h(px(ROW_HEIGHT))
            .flex_none()
            .px_1()
            .gap_1()
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .child(
                        h_flex()
                            .id("history-project-filter")
                            .debug_selector(|| "history-project-filter".to_owned())
                            .h(px(ROW_HEIGHT - 4.))
                            .px_1p5()
                            .gap_1p5()
                            .rounded_sm()
                            .cursor_pointer()
                            .when(menu_open, |this| this.bg(color(style::ROW_HOVER)))
                            .hover(|this| this.bg(color(style::ROW_HOVER)))
                            .tooltip(Tooltip::text(FILTER_HISTORY_BY_PROJECT))
                            .child(
                                Icon::new(IconName::Folder)
                                    .size(IconSize::Small)
                                    .color(Color::Muted),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(Label::new(self.history_project_label()).truncate()),
                            )
                            .child(
                                Icon::new(IconName::ChevronDown)
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                // Outside dismissal can run earlier during the same mouse-up.
                                this.toggle_history_project_menu(cx);
                            })),
                    )
                    .when(menu_open, |this| {
                        this.child(deferred(
                            anchored()
                                .anchor(gpui::Anchor::TopLeft)
                                .child(self.render_history_project_menu(cx)),
                        ))
                    }),
            )
            .child(
                div()
                    .debug_selector(|| "history-archive-filter".to_owned())
                    .child(
                        IconButton::new("history-archive-filter", IconName::Archive)
                            .icon_size(IconSize::Small)
                            .icon_color(Color::Muted)
                            .toggle_state(list.history_archived_only)
                            .tooltip(Tooltip::text(SHOW_ARCHIVED_THREADS))
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.toggle_history_archived_only(cx);
                            })),
                    ),
            )
    }

    /// The menu of the project filter: "All Projects" and each project, with a check on the one
    /// in effect.
    fn render_history_project_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let chosen = self.settings.list.history_project;
        panel("history-project-menu")
            .mt_1()
            .w(px(220.))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if this.history_project_menu_open() {
                    this.header_menu = None;
                    cx.notify();
                }
            }))
            .child(
                project_option(
                    "history-project-all".to_owned(),
                    ALL_PROJECTS.into(),
                    chosen.is_none(),
                )
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.set_history_project(None, cx);
                })),
            )
            .child(
                v_flex()
                    .id("history-project-options")
                    .max_h(px(PROJECT_LIST_HEIGHT))
                    .overflow_y_scroll()
                    .children(self.data.projects.iter().map(|project| {
                        let id = project.id;
                        project_option(
                            format!("history-project-{id}"),
                            self.project_label(id, project.name.clone()).into(),
                            chosen == Some(id),
                        )
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.set_history_project(Some(id), cx);
                            },
                        ))
                    })),
            )
    }
}

/// A choice of the project menu, with a check on the one in effect.
fn project_option(id: String, label: SharedString, checked: bool) -> Stateful<Div> {
    let selector = if checked {
        format!("{id}-checked")
    } else {
        id.clone()
    };
    h_flex()
        .id(SharedString::from(id))
        .debug_selector(move || selector)
        .h(px(24.))
        .flex_none()
        .px_2()
        .gap_2()
        .justify_between()
        .rounded_sm()
        .cursor_pointer()
        .hover(|row| row.bg(color(style::ROW_HOVER)))
        .child(Label::new(label).size(LabelSize::Small).truncate())
        .when(checked, |row| {
            row.child(
                Icon::new(IconName::Check)
                    .size(IconSize::XSmall)
                    .color(Color::Accent),
            )
        })
}
