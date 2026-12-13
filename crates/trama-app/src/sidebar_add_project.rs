//! "Add Project" in the header of the sidebar (#216), as the reference's `add-project` button
//! (print 7): a folder with `+` that opens a menu with "Search projects…", the projects the
//! sidebar knows but does not list, "Open Git Project…" and "Clone Git Project…".
//!
//! A known project is one that "Remove from Sidebar" took off the list: choosing it brings it
//! back, unfolds it and opens an empty thread in it, as the reference's `add_project_to_sidebar`.
//! "Open Git Project…" asks the system for a folder and adds it the same way, and "Clone Git
//! Project…" opens the `CloneProjectModal`, which clones a repository, or fetches the one the
//! managed folder already has, and adds the project (`trama_runtime::Runtime::clone_project`).
//!
//! The Trama has no GitHub account behind it, so the modal asks for the address of the repository
//! where the reference lists the repositories of the account.

use std::path::PathBuf;

use editor::Editor;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Entity, FocusHandle, Focusable as _,
    PathPromptOptions, Subscription, Task, WeakEntity, Window,
};
use tokio::task::AbortHandle;
use trama_core::WorkspaceId;
use ui::prelude::*;
use ui::{PopoverMenu, Tooltip};

use super::context_menu::{Dialog, modal, settled};
use super::{Sidebar, SidebarEvent};
use crate::search_menu::{SearchMenu, SearchMenuDelegate, search_rank};
use crate::sidebar_settings::PROJECTS_GROUP;
use crate::style::{self, color};

/// The tooltip of the button, and what the reference calls the action.
pub const ADD_PROJECT: &str = "Add Project";
/// The search field of the menu, and what it says when nothing matches.
pub const SEARCH_PROJECTS: &str = "Search projects…";
pub const NO_PROJECTS_FOUND: &str = "No projects found";
/// The entry that picks a folder of the system.
pub const OPEN_GIT_PROJECT: &str = "Open Git Project…";
/// The entry that opens the modal, and its title.
pub const CLONE_GIT_PROJECT: &str = "Clone Git Project…";
pub const CLONE_GIT_PROJECT_TITLE: &str = "Clone Git Project";
/// What the modal says while it looks for the project in the managed folder, clones it or fetches
/// it.
pub const FINDING_PROJECTS: &str = "Finding existing projects…";
pub const CLONING_PROJECT: &str = "Cloning project…";
pub const FETCHING_PROJECT: &str = "Fetching project…";
/// What the modal says when git fails, above its "Copy Git error".
pub const CLONE_FAILED: &str = "Couldn't clone or fetch the Git project.";
pub const COPY_GIT_ERROR: &str = "Copy Git error";
/// The empty field of the address.
pub const REPOSITORY_ADDRESS: &str = "Git repository URL";

#[derive(Clone, Copy)]
enum ProjectEntry {
    Open,
    Clone,
}

impl ProjectEntry {
    const ALL: [Self; 2] = [Self::Open, Self::Clone];

    const fn display(self) -> (&'static str, &'static str, IconName) {
        match self {
            Self::Open => (
                "header-open-git-project",
                OPEN_GIT_PROJECT,
                IconName::FolderOpen,
            ),
            Self::Clone => (
                "header-clone-git-project",
                CLONE_GIT_PROJECT,
                IconName::Copy,
            ),
        }
    }
}

/// A project the menu offers.
#[derive(Debug, Clone)]
struct Known {
    id: WorkspaceId,
    name: String,
}

/// The menu of the button: the known projects that match the search, then the two entries.
pub struct AddProjectMenu {
    sidebar: WeakEntity<Sidebar>,
    known: Vec<Known>,
    matches: Vec<Known>,
}

impl AddProjectMenu {
    fn result_rows(&self) -> usize {
        self.matches.len().max(1)
    }

    fn footer(&self, row: usize) -> Option<ProjectEntry> {
        ProjectEntry::ALL
            .get(row.checked_sub(self.result_rows())?)
            .copied()
    }
}

impl SearchMenuDelegate for AddProjectMenu {
    fn placeholder(&self) -> &'static str {
        SEARCH_PROJECTS
    }

    fn update(&mut self, query: &str, _: &App) {
        let mut matches: Vec<_> = self
            .known
            .iter()
            .filter_map(|project| search_rank(query, &project.name).map(|rank| (rank, project)))
            .collect();
        matches.sort_by_key(|(rank, _)| *rank);
        self.matches = matches
            .into_iter()
            .map(|(_, project)| project.clone())
            .collect();
    }

    fn row_count(&self) -> usize {
        self.result_rows() + self.footer_rows()
    }

    fn selectable(&self, row: usize) -> bool {
        row < self.matches.len() || self.footer(row).is_some()
    }

    fn row_key(&self, row: usize) -> std::ffi::OsString {
        match self.matches.get(row) {
            Some(project) => project.id.to_string().into(),
            None => self
                .footer(row)
                .map_or("no-projects", |entry| entry.display().0)
                .into(),
        }
    }

    fn render_row(&self, row: usize, _: bool) -> AnyElement {
        if let Some(entry) = self.footer(row) {
            let (selector, label, icon) = entry.display();
            return div()
                .when(row == self.result_rows(), |this| {
                    this.border_t_1().border_color(color(style::BORDER_VARIANT))
                })
                .p_0p5()
                .child(menu_row(selector.to_owned(), label.to_owned(), icon))
                .into_any_element();
        }
        match self.matches.get(row) {
            Some(project) => menu_row(
                format!("header-add-project-{}", project.id),
                project.name.clone(),
                IconName::Folder,
            ),
            None => div()
                .debug_selector(|| "header-add-project-none".to_owned())
                .px_2()
                .py_1()
                .child(
                    Label::new(NO_PROJECTS_FOUND)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        }
    }

    fn confirm(&mut self, row: usize, window: &mut Window, cx: &mut App) {
        let sidebar = self.sidebar.clone();
        if let Some(project) = self.matches.get(row) {
            let id = project.id;
            sidebar
                .update(cx, |sidebar, cx| sidebar.add_to_sidebar(id, cx))
                .ok();
            return;
        }
        match self.footer(row) {
            Some(ProjectEntry::Open) => {
                sidebar.update(cx, Sidebar::open_git_project).ok();
            }
            Some(ProjectEntry::Clone) => {
                // Let the menu restore focus before the modal takes it.
                window
                    .spawn(cx, async move |cx| {
                        sidebar.update_in(cx, Sidebar::open_clone_modal).ok();
                    })
                    .detach();
            }
            None => {}
        }
    }

    fn footer_rows(&self) -> usize {
        ProjectEntry::ALL.len()
    }
}

fn menu_row(selector: String, label: String, icon: IconName) -> AnyElement {
    h_flex()
        .debug_selector(move || selector)
        .px_2()
        .py_1()
        .gap_1p5()
        .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
        .child(Label::new(label).size(LabelSize::Small))
        .into_any_element()
}

/// Where the clone is: the modal's address field and what the clone is doing.
pub(super) struct CloneProject {
    url: Entity<Editor>,
    previous_focus: Option<FocusHandle>,
    state: CloneState,
    task: Option<Task<()>>,
    _on_window_closed: Subscription,
}

/// The modal owns its Tokio work through the GPUI task that awaits it.
struct AbortGit(AbortHandle);

impl Drop for AbortGit {
    fn drop(&mut self) {
        self.0.abort();
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CloneState {
    Idle,
    Finding,
    Cloning,
    Fetching,
    /// Git failed, with what it said.
    Failed(String),
}

impl CloneState {
    const fn running(&self) -> bool {
        matches!(self, Self::Finding | Self::Cloning | Self::Fetching)
    }
}

impl Sidebar {
    /// The projects the menu offers: the ones taken off the sidebar, in the sidebar's order.
    fn known_projects(&self) -> Vec<Known> {
        let hidden = &self.settings.list.hidden_projects;
        self.data
            .projects
            .iter()
            .filter(|project| hidden.contains(&project.id))
            .map(|project| Known {
                id: project.id,
                name: self.project_label(project.id, project.name.clone()),
            })
            .collect()
    }

    /// Whether the menu of the button is open.
    pub fn add_project_menu_open(&self) -> bool {
        self.add_project_menu.is_deployed()
    }

    /// The button of the header: a folder with `+` and its menu. On hover, as the reference's
    /// other header buttons, and while its menu is open.
    pub(super) fn render_add_project_button(
        &self,
        hover: Option<String>,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let sidebar = cx.weak_entity();
        // The menu lists what the sidebar knew when it was drawn.
        let known = self.known_projects();
        let open = self.add_project_menu.is_deployed();
        let button = IconButton::new("sidebar-add-project-button", IconName::FolderAdd)
            .icon_size(IconSize::Small)
            .icon_color(Color::Muted)
            .toggle_state(open)
            .when_some(hover.filter(|_| !open), |this, hover| {
                this.visible_on_hover(hover)
            });
        div()
            .id("sidebar-add-project-wrapper")
            .debug_selector(|| "sidebar-add-project".to_owned())
            // A click on the button must not fold the section it sits in.
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(
                PopoverMenu::new("sidebar-add-project-popover")
                    .anchor(gpui::Anchor::TopLeft)
                    .attach(gpui::Anchor::BottomLeft)
                    .with_handle(self.add_project_menu.clone())
                    .menu(move |window, cx| {
                        let delegate = AddProjectMenu {
                            sidebar: sidebar.clone(),
                            known: known.clone(),
                            matches: Vec::new(),
                        };
                        Some(cx.new(|cx| SearchMenu::new(delegate, window, cx)))
                    })
                    .trigger_with_tooltip(button, Tooltip::text(ADD_PROJECT)),
            )
    }

    /// Adds the project to the sidebar as the reference's `add_project_to_sidebar`: it comes back
    /// if it was removed, its section and the project open, and an empty thread opens in it.
    pub fn add_to_sidebar(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        self.reveal_added_project(project, true, cx);
    }

    fn reveal_added_project(
        &mut self,
        project: WorkspaceId,
        empty_only: bool,
        cx: &mut Context<Self>,
    ) {
        if self.settings.list.hidden_projects.contains(&project) {
            self.settings.set_project_hidden(project, false);
        }
        self.settings.unfold(PROJECTS_GROUP);
        self.settings.unfold(&project.to_string());
        cx.emit(SidebarEvent::ProjectRevealed {
            project,
            empty_only,
        });
        cx.notify();
    }

    /// "Open Git Project…": asks the system for a folder and opens an empty thread in it.
    pub fn open_git_project(&mut self, cx: &mut Context<Self>) {
        Self::pick_project_folder(true, cx);
    }

    pub(crate) fn open_project_shortcut(cx: &Context<Self>) {
        Self::pick_project_folder(false, cx);
    }

    fn pick_project_folder(empty_only: bool, cx: &Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else {
                return;
            };
            let Some(dir) = paths.into_iter().next() else {
                return;
            };
            this.update(cx, |this, cx| this.add_project_folder(dir, empty_only, cx))
                .ok();
        })
        .detach();
    }

    /// Opens the folder as a project of the instance and adds it to the sidebar.
    fn add_project_folder(&self, dir: PathBuf, empty_only: bool, cx: &Context<Self>) {
        let runtime = self.host.runtime().clone();
        let opened = self
            .host
            .spawn(async move { runtime.open_workspace(dir).await });
        cx.spawn(async move |this, cx| {
            let opened = settled(opened.await);
            this.update(cx, |this, cx| match opened {
                Ok(opened) => this.reveal_added_project(opened.opened.workspace.id, empty_only, cx),
                Err(error) => {
                    tracing::warn!(%error, "the project could not be added");
                    this.dialog = Some(Dialog::Notice {
                        title: "Add Project".to_owned(),
                        message: format!("Couldn't add project: {error}"),
                    });
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Opens the modal of "Clone Git Project…", with the address field focused.
    pub fn open_clone_modal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let previous_focus = window.focused(cx);
        let window_id = window.window_handle().window_id();
        let sidebar = cx.weak_entity();
        let on_window_closed = cx.on_window_closed(move |cx, closed| {
            if closed == window_id {
                sidebar
                    .update(cx, |sidebar, _| sidebar.clone_project = None)
                    .ok();
            }
        });
        let url = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(REPOSITORY_ADDRESS, window, cx);
            editor
        });
        window.focus(&url.read(cx).focus_handle(cx), cx);
        self.header_menu = None;
        self.clone_project = Some(CloneProject {
            url,
            previous_focus,
            state: CloneState::Idle,
            task: None,
            _on_window_closed: on_window_closed,
        });
        cx.notify();
    }

    /// Opens or closes the menu of the "Add Project" button.
    pub fn toggle_add_project_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_project_menu.toggle(window, cx);
    }

    /// Writes the address in the field of the modal, as the person types it.
    pub fn set_clone_address(
        &mut self,
        address: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(clone) = &self.clone_project {
            clone
                .url
                .update(cx, |editor, cx| editor.set_text(address, window, cx));
        }
    }

    /// Whether the modal of "Clone Git Project…" is open.
    pub const fn clone_modal_open(&self) -> bool {
        self.clone_project.is_some()
    }

    /// What the modal says, if it is open.
    pub fn clone_status(&self) -> Option<&str> {
        Some(match &self.clone_project.as_ref()?.state {
            CloneState::Idle => "",
            CloneState::Finding => FINDING_PROJECTS,
            CloneState::Cloning => CLONING_PROJECT,
            CloneState::Fetching => FETCHING_PROJECT,
            CloneState::Failed(_) => CLONE_FAILED,
        })
    }

    /// Clones the repository, or fetches it where the managed folder has it, and adds the
    /// project: the three steps the modal names.
    pub fn start_clone(&mut self, cx: &mut Context<Self>) {
        let Some(clone) = &mut self.clone_project else {
            return;
        };
        let url = clone.url.read(cx).text(cx);
        if clone.state.running() || url.trim().is_empty() {
            return;
        }
        clone.state = CloneState::Finding;
        let runtime = self.host.runtime().clone();
        let host = self.host.clone();
        let task = cx.spawn(async move |this, cx| {
            let finding = {
                let runtime = runtime.clone();
                host.spawn(async move { runtime.find_clone_target(&url).await })
            };
            let _abort_finding = AbortGit(finding.abort_handle());
            let target = match settled(finding.await) {
                Ok(target) => target,
                Err(error) => {
                    this.update(cx, |this, cx| this.clone_failed(Some(error), cx))
                        .ok();
                    return;
                }
            };
            let state = if target.existing {
                CloneState::Fetching
            } else {
                CloneState::Cloning
            };
            if !matches!(
                this.update(cx, |this, cx| {
                    let Some(clone) = &mut this.clone_project else {
                        return false;
                    };
                    clone.state = state;
                    cx.notify();
                    true
                }),
                Ok(true)
            ) {
                return;
            }
            let running = host.spawn(async move { runtime.clone_project(&target).await });
            let _abort_running = AbortGit(running.abort_handle());
            let cloned = settled(running.await);
            this.update(cx, |this, cx| match cloned {
                Ok(root) => {
                    this.clone_project = None;
                    this.add_project_folder(root, true, cx);
                    cx.notify();
                }
                Err(error) => this.clone_failed(Some(error), cx),
            })
            .ok();
        });
        if let Some(clone) = &mut self.clone_project {
            clone.task = Some(task);
        }
        cx.notify();
    }

    fn clone_failed(&mut self, error: Option<String>, cx: &mut Context<Self>) {
        let error = error.unwrap_or_default();
        tracing::warn!(%error, "the project was not cloned");
        if let Some(clone) = &mut self.clone_project {
            clone.state = CloneState::Failed(error);
            cx.notify();
        }
    }

    /// Closes the modal, and stops the clone it runs.
    pub fn cancel_clone(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(clone) = self.clone_project.take()
            && let Some(focus) = clone.previous_focus
        {
            window.focus(&focus, cx);
        }
        cx.notify();
    }

    /// Puts what git said on the clipboard, for "Copy Git error".
    pub fn copy_git_error(&self, cx: &mut Context<Self>) {
        if let Some(CloneState::Failed(error)) = self.clone_project.as_ref().map(|c| &c.state) {
            cx.write_to_clipboard(ClipboardItem::new_string(error.clone()));
        }
    }

    pub(super) fn render_clone_modal(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let clone = self.clone_project.as_ref()?;
        let running = clone.state.running();
        let empty = clone.url.read(cx).text(cx).trim().is_empty();
        let status = self.clone_status().filter(|status| !status.is_empty());
        let failed = match &clone.state {
            CloneState::Failed(error) => Some(error.clone()),
            _ => None,
        };
        Some(
            modal("clone-project-modal", 400.)
                .child(Label::new(CLONE_GIT_PROJECT_TITLE))
                .child(
                    div()
                        .debug_selector(|| "clone-project-url".to_owned())
                        .key_context("CloneUrl")
                        .px_2()
                        .py_1()
                        .rounded_sm()
                        .border_1()
                        .border_color(color(style::BORDER_VARIANT))
                        .child(clone.url.clone()),
                )
                .when_some(status, |this, status| {
                    this.child(
                        div()
                            .debug_selector(|| "clone-project-status".to_owned())
                            .child(Label::new(status.to_owned()).size(LabelSize::Small).color(
                                if failed.is_some() {
                                    Color::Error
                                } else {
                                    Color::Muted
                                },
                            )),
                    )
                })
                .when_some(failed, |this, error| {
                    this.child(
                        div()
                            .debug_selector(|| "clone-project-error".to_owned())
                            .max_h(px(96.))
                            .overflow_hidden()
                            .child(
                                Label::new(error)
                                    .size(LabelSize::XSmall)
                                    .color(Color::Muted),
                            ),
                    )
                    .child(
                        div().debug_selector(|| "copy-git-error".to_owned()).child(
                            Button::new("copy-git-error", COPY_GIT_ERROR)
                                .style(ButtonStyle::Subtle)
                                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                    this.copy_git_error(cx);
                                })),
                        ),
                    )
                })
                .child(
                    h_flex()
                        .mt_1()
                        .gap_2()
                        .justify_end()
                        .child(
                            div()
                                .debug_selector(|| "clone-project-cancel".to_owned())
                                .child(
                                    Button::new("clone-project-cancel", "Cancel")
                                        .style(ButtonStyle::Subtle)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.cancel_clone(window, cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .debug_selector(|| "clone-project-confirm".to_owned())
                                .child(
                                    Button::new("clone-project-confirm", "Clone")
                                        .style(ButtonStyle::Filled)
                                        .disabled(running || empty)
                                        .on_click(
                                            cx.listener(|this, _, _, cx| this.start_clone(cx)),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}
