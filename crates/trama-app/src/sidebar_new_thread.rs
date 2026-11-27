//! The new threads of the sidebar (#155, #156): the menu of the "New Thread" button, "New Thread
//! in", lists the projects and "No Project", as the reference's `sidebar-new-thread-menu`, and
//! the context menu of a project has "New Thread in…". A thread created in a project is empty: its
//! isolated checkout is born with its first turn, in the runtime.

use std::future::Future;

use gpui::{ClickEvent, MouseButton, Point};
use trama_core::{Thread, WorkspaceId};
use trama_runtime::RuntimeError;
use ui::prelude::*;

use super::Sidebar;
use super::context_menu::{menu_row, panel};
use crate::style::{self, color};

/// The context menu of a project, where the person clicked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct ProjectMenu {
    pub project: WorkspaceId,
    pub position: Point<Pixels>,
}

impl Sidebar {
    /// Creates a thread without a project (#155, "No Project") and opens it once listed.
    pub fn new_thread_without_project(&mut self, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        self.create_and_open(
            async move { runtime.create_thread_without_project().await },
            cx,
        );
    }

    /// Creates an empty thread in the project (#156, "New Thread in") and opens it once listed,
    /// with its composer.
    pub fn new_thread_in(&mut self, project: WorkspaceId, cx: &mut Context<Self>) {
        let runtime = self.host.runtime().clone();
        self.create_and_open(async move { runtime.create_thread(project).await }, cx);
    }

    /// Opens the context menu of the project where the person clicked.
    pub fn open_project_menu(
        &mut self,
        project: WorkspaceId,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.header_menu = None;
        self.thread_menu = None;
        self.project_menu = Some(ProjectMenu { project, position });
        cx.notify();
    }

    fn create_and_open(
        &mut self,
        create: impl Future<Output = Result<Thread, RuntimeError>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        self.header_menu = None;
        self.project_menu = None;
        cx.notify();
        let created = self.host.spawn(create);
        cx.spawn(async move |this, cx| {
            let created = created.await;
            this.update(cx, |this, cx| match created {
                Ok(Ok(thread)) => this.open_when_listed(thread.id, cx),
                Ok(Err(error)) => tracing::warn!(%error, "the new thread could not be created"),
                Err(error) => tracing::warn!(%error, "the creation of the thread stopped"),
            })
            .ok();
        })
        .detach();
    }

    /// The menu of the "New Thread" button: "New Thread in", with the projects, in the sidebar's
    /// order, and "No Project".
    pub(super) fn render_new_thread_menu(
        &self,
        max_height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let projects = self.data.projects.iter().map(|project| {
            let id = project.id;
            let selector = format!("new-thread-project-{id}");
            h_flex()
                .id(SharedString::from(selector.clone()))
                .debug_selector(move || selector)
                .flex_none()
                .px_2()
                .py_0p5()
                .gap_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|this| this.bg(color(style::ROW_HOVER)))
                .child(
                    Icon::new(IconName::Folder)
                        .size(IconSize::Small)
                        .color(Color::Muted),
                )
                .child(
                    Label::new(project.name.clone())
                        .size(LabelSize::Small)
                        .truncate(),
                )
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    cx.stop_propagation();
                    this.new_thread_in(id, cx);
                }))
        });
        v_flex()
            .id("new-thread-menu")
            .debug_selector(|| "new-thread-menu".to_owned())
            .mt_1()
            .p_1()
            .min_w(px(160.))
            .max_w(px(280.))
            .max_h(max_height)
            .overflow_y_scroll()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.header_menu = None;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .debug_selector(|| "new-thread-in".to_owned())
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .child(
                        Label::new("New Thread in")
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    ),
            )
            .children(projects)
            .child(
                h_flex()
                    .id("new-thread-no-project")
                    .debug_selector(|| "new-thread-no-project".to_owned())
                    .flex_none()
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(Label::new("No Project").size(LabelSize::Small))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.new_thread_without_project(cx);
                    })),
            )
    }

    /// The context menu of a project: "New Thread in…", which creates the thread in it.
    pub(super) fn render_project_menu(menu: ProjectMenu, cx: &Context<Self>) -> AnyElement {
        let project = menu.project;
        panel("sidebar-project-menu")
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.project_menu = None;
                cx.notify();
            }))
            .child(
                menu_row("project-menu-new-thread", "New Thread in…", None).on_click(cx.listener(
                    move |this, _: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        this.new_thread_in(project, cx);
                    },
                )),
            )
            .into_any_element()
    }
}
