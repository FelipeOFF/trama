//! The project row's menu and the actions of a whole list (#160), as the reference's print 8 of
//! 28/11 and `m6-reference-shell.md` §5.3 and §5.8.
//!
//! On hover the project row shows "…" and +. The "…" menu, and the right click, which adds "New
//! Thread in…" (#156), have "Mark All as Unread" and "Archive All", over the project's threads,
//! "Rename in Sidebar", which changes only the name shown (`sidebar.project_names`), and "Remove
//! from Sidebar", which hides the project (`thread_list.hidden_projects`). The filter menu brings
//! it back, under "All Projects". The header of Pinned has "Unpin All", and the one of Archive
//! "Unarchive All", as the reference's `build_pinned_actions_menu` and
//! `build_section_actions_menu`.

use editor::Editor;
use gpui::{
    ClickEvent, Entity, Focusable as _, MouseButton, Point, Subscription, anchored, deferred,
};
use trama_core::{ThreadId, WorkspaceId};
use ui::prelude::*;

use super::context_menu::{menu_row, panel};
use super::sticky::HeaderSurface;
use super::{DraggedProject, HeaderMenu, Sidebar};
use crate::style::{self, color};

/// What the list says when every project was removed, as the reference.
pub const ALL_PROJECTS_REMOVED: &str = "All projects removed";

/// The context menu of a project, where the person clicked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ProjectMenu {
    pub project: WorkspaceId,
    pub position: Point<Pixels>,
    /// Whether it opened with the right click, which also offers "New Thread in…".
    pub new_thread: bool,
}

/// The name the person is typing in the project's row ("Rename in Sidebar").
pub(super) struct ProjectRename {
    pub project: WorkspaceId,
    pub editor: Entity<Editor>,
    _blur: Subscription,
}

/// A list with actions over all its threads, in the "…" of its header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListActions {
    /// "Unpin All".
    Pinned,
    /// "Unarchive All".
    Archive,
}

impl ListActions {
    /// The actions of the section with the group, if it has any.
    pub fn of(group: &str) -> Option<Self> {
        match group {
            crate::thread_list::PINNED_GROUP => Some(Self::Pinned),
            "archive" => Some(Self::Archive),
            _ => None,
        }
    }
}

impl Sidebar {
    /// Opens the context menu of the project where the person clicked: from the "…" of its row,
    /// or with the right click, `new_thread`, which also offers "New Thread in…".
    pub fn open_project_menu(
        &mut self,
        project: WorkspaceId,
        position: Point<Pixels>,
        new_thread: bool,
        cx: &mut Context<Self>,
    ) {
        self.header_menu = None;
        self.thread_menu = None;
        self.project_menu = Some(ProjectMenu {
            project,
            position,
            new_thread,
        });
        cx.notify();
    }

    /// The name the sidebar shows for the project: the one the person gave it, or its own.
    pub(super) fn project_label(&self, project: WorkspaceId, name: String) -> String {
        self.settings
            .project_name(project)
            .map_or(name, str::to_owned)
    }

    /// The project's threads that are not archived, each child right below its parent.
    fn project_threads(&self, project: WorkspaceId) -> Vec<ThreadId> {
        self.data
            .projects
            .iter()
            .find(|listed| listed.id == project)
            .map(|listed| listed.threads.iter().map(|row| row.id).collect())
            .unwrap_or_default()
    }

    /// Opens the "…" menu of Pinned or Archive.
    pub fn open_list_actions(&mut self, actions: ListActions, cx: &mut Context<Self>) {
        self.project_menu = None;
        self.header_menu = Some(HeaderMenu::Actions(actions));
        cx.notify();
    }

    /// Whether the "…" menu of Pinned or Archive is open.
    pub const fn list_actions_open(&self) -> bool {
        matches!(self.header_menu, Some(HeaderMenu::Actions(_)))
    }

    /// Closes the "…" menu of Pinned or Archive.
    pub fn close_list_actions(&mut self, cx: &mut Context<Self>) {
        if self.list_actions_open() {
            self.header_menu = None;
            cx.notify();
        }
    }

    /// "Mark All as Unread": marks every thread of the project unread, in one write.
    pub fn mark_project_unread(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        self.project_menu = None;
        cx.notify();
        let threads = self.project_threads(project);
        if threads.is_empty() {
            return;
        }
        let runtime = self.host.runtime().clone();
        self.run(
            async move { runtime.mark_threads_unread(threads).await },
            "Could not mark threads",
            cx,
        );
    }

    /// "Archive All": archives every thread of the project, the children before their parents;
    /// what one archive warns or refuses shows in one notice at the end.
    pub fn archive_project(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        self.project_menu = None;
        cx.notify();
        let mut threads = self.project_threads(project);
        threads.reverse();
        let runtime = self.host.runtime().clone();
        self.run_reporting(
            async move {
                let mut notices = Vec::new();
                for thread in threads {
                    match runtime.archive_thread(thread).await {
                        Ok(warnings) => notices.extend(warnings),
                        Err(error) => notices.push(error.to_string()),
                    }
                }
                Ok(notices)
            },
            "Could not archive threads",
            |sidebar, notices, cx| {
                if !notices.is_empty() {
                    sidebar.notice("Archive All", notices.join("\n"), cx);
                }
            },
            cx,
        );
    }

    /// "Unpin All": unpins every pinned thread, in one write.
    pub fn unpin_all(&mut self, cx: &mut Context<Self>) {
        self.header_menu = None;
        cx.notify();
        let threads: Vec<ThreadId> = self
            .data
            .all_threads()
            .filter(|row| row.marks.pinned)
            .map(|row| row.id)
            .collect();
        if threads.is_empty() {
            return;
        }
        let runtime = self.host.runtime().clone();
        self.run(
            async move { runtime.set_threads_pinned(threads, false).await },
            "Could not unpin threads",
            cx,
        );
    }

    /// "Unarchive All": brings back the threads of the Archive section, parents before children;
    /// the notices of each show in one at the end.
    pub fn unarchive_all(&mut self, cx: &mut Context<Self>) {
        self.header_menu = None;
        cx.notify();
        let Some(section) = self
            .sections()
            .into_iter()
            .find(|section| section.group == "archive")
        else {
            return;
        };
        let mut threads = Vec::new();
        for block in section.blocks {
            crate::thread_list::flatten(&block.threads, 0, &mut threads);
        }
        let runtime = self.host.runtime().clone();
        self.run_reporting(
            async move {
                let mut notices = Vec::new();
                for row in threads {
                    match runtime.unarchive_thread(row.id).await {
                        Ok(more) => notices.extend(more),
                        Err(error) => notices.push(error.to_string()),
                    }
                }
                Ok(notices)
            },
            "Could not unarchive threads",
            |sidebar, notices, cx| {
                if !notices.is_empty() {
                    sidebar.notice("Unarchive All", notices.join("\n"), cx);
                }
            },
            cx,
        );
    }

    /// "Rename in Sidebar": the project's row turns into a field with the name shown.
    pub fn start_project_rename(
        &mut self,
        project: WorkspaceId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.project_menu = None;
        let Some(name) = self
            .data
            .projects
            .iter()
            .find(|listed| listed.id == project)
            .map(|listed| self.project_label(project, listed.name.clone()))
        else {
            return;
        };
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_text(name, window, cx);
            editor.select_all(&editor::actions::SelectAll, window, cx);
            editor
        });
        let focus = editor.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        let blur = cx.on_blur(&focus, window, |this, _, cx| this.cancel_project_rename(cx));
        self.project_rename = Some(ProjectRename {
            project,
            editor,
            _blur: blur,
        });
        cx.notify();
    }

    /// Whether a project's name is being typed.
    pub(super) const fn renaming_project(&self) -> bool {
        self.project_rename.is_some()
    }

    /// Shows the name typed for the project; a blank one gives it its own name back.
    pub fn confirm_project_rename(&mut self, cx: &mut Context<Self>) {
        let Some(rename) = self.project_rename.take() else {
            return;
        };
        let name = rename.editor.read(cx).text(cx);
        self.settings.set_project_name(rename.project, &name);
        cx.notify();
    }

    /// Leaves the name as it was.
    pub fn cancel_project_rename(&mut self, cx: &mut Context<Self>) {
        if self.project_rename.take().is_some() {
            cx.notify();
        }
    }

    /// "Remove from Sidebar": hides the project, until the filter menu brings it back.
    pub fn remove_project(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        self.project_menu = None;
        self.settings.set_project_hidden(project, true);
        cx.notify();
    }

    /// Shows the project again, or hides it, from the filter menu.
    pub fn toggle_project_shown(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        let hidden = self.settings.list.hidden_projects.contains(&project);
        self.settings.set_project_hidden(project, !hidden);
        cx.notify();
    }

    /// "All Projects": shows every project again.
    pub fn show_all_projects(&mut self, cx: &mut Context<Self>) {
        self.settings.show_all_projects();
        cx.notify();
    }

    /// The project's row: the folder, the name (or the field of "Rename in Sidebar"), and, on
    /// hover, "…" and +.
    pub(super) fn render_project(
        &self,
        id: WorkspaceId,
        name: String,
        surface: HeaderSurface,
        cx: &Context<Self>,
    ) -> AnyElement {
        let group = id.to_string();
        let folded = self.settings.is_collapsed(&group);
        let selector = surface.selector(&format!("project-{id}"));
        let covered = surface == HeaderSurface::Covered;
        let hover = format!("project-row-{id}");
        let menu_open = self.project_menu.is_some_and(|menu| menu.project == id);
        let renaming = self
            .project_rename
            .as_ref()
            .filter(|rename| rename.project == id && !covered)
            .map(|rename| rename.editor.clone());
        let dragged = DraggedProject {
            project: id,
            name: self.project_label(id, name.clone()),
        };
        h_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .group(hover.clone())
            .h(px(super::ROW_HEIGHT))
            .pl(px(9.))
            .pr_1()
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
            .child(match renaming {
                Some(editor) => div()
                    .flex_1()
                    .min_w_0()
                    .key_context("ProjectRename")
                    .debug_selector(move || format!("project-rename-{id}"))
                    .child(editor)
                    .into_any_element(),
                None => div()
                    .flex_1()
                    .min_w_0()
                    .child(Label::new(self.project_label(id, name)).truncate())
                    .into_any_element(),
            })
            .when(!covered, |row| {
                row.child(Self::render_project_buttons(id, hover, menu_open, cx))
            })
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.open_project_menu(id, event.position, true, cx);
                }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_group(&group, cx);
            }))
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
            .into_any_element()
    }

    /// The "…" and + of the project's row, shown on hover; "…" stays while its menu is open.
    fn render_project_buttons(
        id: WorkspaceId,
        hover: String,
        menu_open: bool,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .flex_none()
            .gap_0p5()
            .child(
                div()
                    .debug_selector(move || format!("project-actions-{id}"))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("project-actions-{id}")),
                            IconName::Ellipsis,
                        )
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .toggle_state(menu_open)
                        .when(!menu_open, |this| this.visible_on_hover(hover.clone()))
                        .on_click(cx.listener(
                            move |this, event: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                if menu_open {
                                    this.project_menu = None;
                                    cx.notify();
                                } else {
                                    this.open_project_menu(id, event.position(), false, cx);
                                }
                            },
                        )),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("project-new-thread-{id}"))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("project-new-thread-{id}")),
                            IconName::Plus,
                        )
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .visible_on_hover(hover)
                        .tooltip(ui::Tooltip::text("New Thread"))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                this.new_thread_in(id, cx);
                            },
                        )),
                    ),
            )
    }

    /// The menu of a project, as print 8: "Mark All as Unread" and "Archive All", then "Rename in
    /// Sidebar" and "Remove from Sidebar"; the right click adds "New Thread in…" on top.
    pub(super) fn render_project_menu(menu: ProjectMenu, cx: &Context<Self>) -> AnyElement {
        let project = menu.project;
        panel("sidebar-project-menu")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.project_menu = None;
                cx.notify();
            }))
            .when(menu.new_thread, |this| {
                this.child(
                    menu_row("project-menu-new-thread", "New Thread in…", None).on_click(
                        cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.new_thread_in(project, cx);
                        }),
                    ),
                )
                .child(separator())
            })
            .child(
                menu_row("project-menu-mark-all-unread", "Mark All as Unread", None).on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.mark_project_unread(project, cx);
                    }),
                ),
            )
            .child(
                menu_row("project-menu-archive-all", "Archive All", None).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.archive_project(project, cx);
                    },
                )),
            )
            .child(separator())
            .child(
                menu_row("project-menu-rename", "Rename in Sidebar", None).on_click(cx.listener(
                    move |this, _: &ClickEvent, window, cx| {
                        cx.stop_propagation();
                        this.start_project_rename(project, window, cx);
                    },
                )),
            )
            .child(
                menu_row("project-menu-remove", "Remove from Sidebar", None).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.remove_project(project, cx);
                    },
                )),
            )
            .into_any_element()
    }

    /// The "…" of a section's header with actions over all its threads, shown on hover.
    pub(super) fn render_list_actions(
        &self,
        actions: ListActions,
        hover: String,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let group = match actions {
            ListActions::Pinned => "pinned",
            ListActions::Archive => "archive",
        };
        let open = self.header_menu == Some(HeaderMenu::Actions(actions));
        div()
            .relative()
            .child(
                div()
                    .debug_selector(move || format!("section-actions-{group}"))
                    .child(
                        IconButton::new(
                            SharedString::from(format!("section-actions-{group}")),
                            IconName::Ellipsis,
                        )
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Muted)
                        .toggle_state(open)
                        .when(!open, |this| this.visible_on_hover(hover))
                        .on_click(cx.listener(
                            move |this, _: &ClickEvent, _, cx| {
                                cx.stop_propagation();
                                // Outside dismissal can run earlier during the same mouse-up.
                                this.header_menu = (!open).then_some(HeaderMenu::Actions(actions));
                                cx.notify();
                            },
                        )),
                    ),
            )
            .when(open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::TopRight)
                        .child(render_list_menu(actions, cx)),
                ))
            })
    }
}

fn render_list_menu(actions: ListActions, cx: &Context<Sidebar>) -> impl IntoElement {
    let row = match actions {
        ListActions::Pinned => menu_row("section-menu-unpin-all", "Unpin All", None).on_click(
            cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.unpin_all(cx);
            }),
        ),
        ListActions::Archive => menu_row("section-menu-unarchive-all", "Unarchive All", None)
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.unarchive_all(cx);
            })),
    };
    panel("section-actions-menu")
        .mt_1()
        .on_mouse_down_out(cx.listener(|this, _, _, cx| {
            if matches!(this.header_menu, Some(HeaderMenu::Actions(_))) {
                this.header_menu = None;
                cx.notify();
            }
        }))
        .child(row)
}

fn separator() -> impl IntoElement {
    div().my_1().h(px(1.)).bg(color(style::BORDER_VARIANT))
}

/// "All projects removed", below "Projects" once every project was removed.
pub(super) fn render_projects_removed() -> AnyElement {
    div()
        .debug_selector(|| "projects-removed".to_owned())
        .h(px(super::ROW_HEIGHT))
        .pl(px(super::THREAD_INDENT))
        .flex()
        .items_center()
        .child(
            Label::new(ALL_PROJECTS_REMOVED)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
        .into_any_element()
}
