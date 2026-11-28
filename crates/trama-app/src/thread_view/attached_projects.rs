//! "Add Project to Thread" in the composer bar (#150, L31), as the reference's
//! `thread_view::AddProject` (⌘⇧A): the folder icon with `+` opens a picker of the other projects
//! of the instance, with "Search projects…" (#160), and "Open Git Project…", which picks a folder;
//! the project chosen is attached to the thread under its folder's name. Each attached project
//! shows as a chip in the bar, with a button that takes it out of the thread.

use gpui::{AnyElement, ClickEvent, DismissEvent, Entity, PathPromptOptions, WeakEntity};
use trama_runtime::AttachableProject;
use ui::prelude::*;
use ui::{PopoverMenu, Tooltip};

use super::ThreadView;
use crate::search_menu::{SearchMenu, SearchMenuDelegate};
use crate::style::{self, color};
use crate::thread_store::{AttachedProject, ThreadStore};

/// The reference's label of the action, and the header of its menu.
pub const ADD_PROJECT_TO_THREAD: &str = "Add Project to Thread";
/// The reference's entry that picks a folder of the system ("Open Git Project…").
pub const OPEN_GIT_PROJECT: &str = "Open Git Project…";
/// The reference's description of taking a project out of the thread.
pub const REMOVE_PROJECT: &str = "Removes a project folder from the current thread.";
/// The reference's search field of the menu, and what it says when nothing matches.
pub const SEARCH_PROJECTS: &str = "Search projects…";
pub const NO_PROJECTS_FOUND: &str = "No projects found";

/// The projects of the menu of "Add Project to Thread" that match the search.
pub struct AddProjectDelegate {
    store: WeakEntity<ThreadStore>,
    matches: Vec<AttachableProject>,
}

/// Whether the name has the letters of the query in order, whatever the case.
pub fn matches_query(name: &str, query: &str) -> bool {
    let mut letters = name.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .filter(|letter| !letter.is_whitespace())
        .flat_map(char::to_lowercase)
        .all(|wanted| letters.any(|letter| letter == wanted))
}

impl SearchMenuDelegate for AddProjectDelegate {
    fn placeholder(&self) -> &'static str {
        SEARCH_PROJECTS
    }

    fn update(&mut self, query: &str, cx: &App) {
        let offered = self
            .store
            .upgrade()
            .and_then(|store| store.read(cx).place().map(|place| place.attachable.clone()))
            .unwrap_or_default();
        self.matches = offered
            .into_iter()
            .filter(|project| matches_query(&project.name, query))
            .collect();
    }

    fn row_count(&self) -> usize {
        self.matches.len().max(1)
    }

    fn selectable(&self, row: usize) -> bool {
        row < self.matches.len()
    }

    fn render_row(&self, row: usize, _: bool) -> AnyElement {
        let Some(project) = self.matches.get(row) else {
            return menu_note("add-project-no-matches", NO_PROJECTS_FOUND);
        };
        menu_row(
            format!("add-project-{}", project.name),
            project.name.clone(),
            IconName::Folder,
        )
    }

    fn confirm(&mut self, row: usize, _: &mut Window, cx: &mut App) {
        if let Some(project) = self.matches.get(row) {
            let root = project.root.clone();
            self.store
                .update(cx, |store, cx| store.attach_project(root, cx))
                .ok();
        }
    }

    fn render_header(&self) -> Option<AnyElement> {
        Some(
            div()
                .debug_selector(|| "add-project-header".to_owned())
                .px_2()
                .pt_1p5()
                .child(
                    Label::new(ADD_PROJECT_TO_THREAD)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .into_any_element(),
        )
    }

    fn render_footer(&self, cx: &mut Context<SearchMenu<Self>>) -> Option<AnyElement> {
        let store = self.store.clone();
        Some(
            div()
                .border_t_1()
                .border_color(color(style::BORDER_VARIANT))
                .p_1()
                .child(
                    div()
                        .id("add-project-open-folder")
                        .cursor_pointer()
                        .rounded_sm()
                        .hover(|this| this.bg(color(style::ROW_HOVER)))
                        .child(menu_row(
                            "add-project-open-folder".to_owned(),
                            OPEN_GIT_PROJECT.to_owned(),
                            IconName::FolderOpen,
                        ))
                        .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                            pick_folder(store.clone(), cx);
                            cx.emit(DismissEvent);
                        })),
                )
                .into_any_element(),
        )
    }
}

impl ThreadView {
    /// Whether the menu of "Add Project to Thread" is open.
    pub fn add_project_menu_open(&self) -> bool {
        self.add_project_menu.is_deployed()
    }

    /// Opens or closes the menu of "Add Project to Thread" (⌘⇧A).
    pub fn toggle_add_project_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.add_project_menu.toggle(window, cx);
    }

    /// The button of "Add Project to Thread", with its menu.
    pub(super) fn render_add_project_button(&self) -> AnyElement {
        let store = self.store.downgrade();
        let button = IconButton::new("bar-add-project-button", IconName::FolderAdd)
            .icon_size(IconSize::Small)
            .icon_color(Color::Muted);
        div()
            .debug_selector(|| "bar-add-project".to_owned())
            .pl_1()
            .child(
                PopoverMenu::new("add-project-popover")
                    .anchor(gpui::Anchor::BottomLeft)
                    .attach(gpui::Anchor::TopLeft)
                    .with_handle(self.add_project_menu.clone())
                    .menu(move |window, cx| Some(build_add_project_menu(&store, window, cx)))
                    .trigger_with_tooltip(button, Tooltip::text(ADD_PROJECT_TO_THREAD)),
            )
            .into_any_element()
    }

    /// The chips of the projects attached to the thread, each with its button to take it out.
    pub(super) fn render_attached_projects(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let attached = self
            .store
            .read(cx)
            .place()
            .map(|place| place.attached.clone())
            .unwrap_or_default();
        attached
            .into_iter()
            .map(|project| Self::render_attached_chip(project, cx))
            .collect()
    }

    fn render_attached_chip(project: AttachedProject, cx: &Context<Self>) -> AnyElement {
        let alias = project.alias;
        let selector = alias.clone();
        let remove = format!("remove-attached-{alias}");
        h_flex()
            .debug_selector(move || format!("bar-attached-{selector}"))
            .gap_1()
            .pl_1()
            .child(
                Icon::new(IconName::Folder)
                    .size(IconSize::Small)
                    .color(Color::Muted),
            )
            .child(Label::new(alias.clone()).size(LabelSize::Small))
            .child(
                div().debug_selector(move || remove).child(
                    IconButton::new(
                        SharedString::from(format!("remove-{alias}")),
                        IconName::Close,
                    )
                    .icon_size(IconSize::XSmall)
                    .icon_color(Color::Muted)
                    .tooltip(Tooltip::text(REMOVE_PROJECT))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let alias = alias.clone();
                        this.store
                            .update(cx, |store, cx| store.detach_project(alias, cx));
                    })),
                ),
            )
            .into_any_element()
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

fn menu_note(selector: &'static str, text: &'static str) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .px_2()
        .py_1()
        .child(Label::new(text).size(LabelSize::Small).color(Color::Muted))
        .into_any_element()
}

/// The menu of "Add Project to Thread", which reads the projects again as it opens, since a
/// project may have been added to the instance after the place was read.
fn build_add_project_menu(
    store: &WeakEntity<ThreadStore>,
    window: &mut Window,
    cx: &mut App,
) -> Entity<SearchMenu<AddProjectDelegate>> {
    let reloaded = store.update(cx, ThreadStore::reload_attachable).ok();
    let delegate = AddProjectDelegate {
        store: store.clone(),
        matches: Vec::new(),
    };
    let menu = cx.new(|cx| SearchMenu::new(delegate, window, cx));
    if let Some(reloaded) = reloaded {
        menu.update(cx, |_, cx| {
            cx.spawn(async move |menu, cx| {
                reloaded.await;
                menu.update(cx, SearchMenu::refresh).ok();
            })
            .detach();
        });
    }
    menu
}

/// Asks the system for a folder and attaches it to the thread.
fn pick_folder(store: WeakEntity<ThreadStore>, cx: &App) {
    let picked = cx.prompt_for_paths(PathPromptOptions {
        files: false,
        directories: true,
        multiple: false,
        prompt: Some("Add".into()),
    });
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(paths))) = picked.await else {
            return;
        };
        let Some(dir) = paths.into_iter().next() else {
            return;
        };
        store
            .update(cx, |store, cx| store.attach_project(dir, cx))
            .ok();
    })
    .detach();
}

#[cfg(test)]
#[path = "attached_projects_tests.rs"]
mod tests;
