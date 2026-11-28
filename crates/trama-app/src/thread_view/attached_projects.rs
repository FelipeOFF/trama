//! "Add Project to Thread" in the composer bar (#150, L31), as the reference's
//! `thread_view::AddProject` (⌘⇧A): the folder icon with `+` opens a menu of the other projects
//! of the instance and "Open Git Project…", which picks a folder; the project chosen is attached
//! to the thread under its folder's name. Each attached project shows as a chip in the bar, with a
//! button that takes it out of the thread.

use gpui::{AnyElement, Entity, PathPromptOptions, WeakEntity};
use ui::prelude::*;
use ui::{ContextMenu, PopoverMenu, Tooltip};

use super::ThreadView;
use crate::thread_store::{AttachedProject, ThreadStore};

/// The reference's label of the action, and the header of its menu.
pub const ADD_PROJECT_TO_THREAD: &str = "Add Project to Thread";
/// The reference's entry that picks a folder of the system ("Open Git Project…").
pub const OPEN_GIT_PROJECT: &str = "Open Git Project…";
/// The reference's description of taking a project out of the thread.
pub const REMOVE_PROJECT: &str = "Removes a project folder from the current thread.";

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
                    .menu(move |window, cx| Some(Self::build_add_project_menu(&store, window, cx)))
                    .trigger_with_tooltip(button, Tooltip::text(ADD_PROJECT_TO_THREAD)),
            )
            .into_any_element()
    }

    fn build_add_project_menu(
        store: &WeakEntity<ThreadStore>,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<ContextMenu> {
        let reloaded = store.update(cx, ThreadStore::reload_attachable).ok();
        let store = store.clone();
        let menu = ContextMenu::build_persistent(window, cx, move |menu, _, cx| {
            let offered = store
                .upgrade()
                .and_then(|store| store.read(cx).place().map(|place| place.attachable.clone()))
                .unwrap_or_default();
            let mut menu = menu
                .keep_open_on_confirm(false)
                .header(ADD_PROJECT_TO_THREAD);
            for project in offered {
                let selector = format!("add-project-{}", project.name);
                let label = project.name.clone();
                let store = store.clone();
                menu = menu.custom_entry(
                    move |_, _| menu_label(selector.clone(), label.clone(), IconName::Folder),
                    move |_, cx| {
                        let root = project.root.clone();
                        store
                            .update(cx, |store, cx| store.attach_project(root, cx))
                            .ok();
                    },
                );
            }
            let store = store.clone();
            menu.separator().custom_entry(
                |_, _| {
                    menu_label(
                        "add-project-open-folder".to_owned(),
                        OPEN_GIT_PROJECT.to_owned(),
                        IconName::FolderOpen,
                    )
                },
                move |_, cx| pick_folder(store.clone(), cx),
            )
        });
        if let Some(reloaded) = reloaded {
            menu.update(cx, |_, cx| {
                cx.spawn_in(window, async move |menu, cx| {
                    reloaded.await;
                    menu.update_in(cx, ContextMenu::rebuild).ok();
                })
                .detach();
            });
        }
        menu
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

fn menu_label(selector: String, label: String, icon: IconName) -> AnyElement {
    h_flex()
        .debug_selector(move || selector)
        .gap_1p5()
        .child(Icon::new(icon).size(IconSize::Small).color(Color::Muted))
        .child(Label::new(label))
        .into_any_element()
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
