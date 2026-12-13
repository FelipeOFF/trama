//! The open thread's title and its inline editor.

use crate::sidebar::Sidebar;
use gpui::{MouseButton, MouseDownEvent};
use ui::prelude::*;

use super::TramaWindow;

impl TramaWindow {
    pub(super) fn rename_open_thread(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(open) = &self.thread {
            self.sidebar.update(cx, |sidebar, cx| {
                sidebar.rename_header(open.row.id, window, cx);
            });
        }
    }

    pub(super) fn render_thread_title(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let open = self.thread.as_ref()?;
        let thread = open.row.id;
        let Some(editor) = self.sidebar.read(cx).header_rename_editor(thread) else {
            return Some(
                div()
                    .id("thread-header-title")
                    .debug_selector(move || format!("thread-header-title-{thread}"))
                    .min_w_0()
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                            this.sidebar.update(cx, |sidebar, cx| {
                                sidebar.open_header_thread_menu(thread, event.position, cx);
                            });
                        }),
                    )
                    .child(
                        Label::new(open.row.title.clone())
                            .color(Color::Muted)
                            .truncate(),
                    )
                    .into_any_element(),
            );
        };
        Some(
            div()
                .debug_selector(move || format!("header-thread-rename-{thread}"))
                .key_context("ThreadRename")
                .flex_1()
                .min_w_0()
                .on_action(cx.listener(|this, _: &menu::Confirm, _, cx| {
                    this.sidebar.update(cx, Sidebar::confirm_rename);
                }))
                .on_action(cx.listener(|this, _: &menu::Cancel, _, cx| {
                    this.sidebar.update(cx, Sidebar::cancel_rename);
                }))
                .child(editor)
                .into_any_element(),
        )
    }

    pub(super) fn render_thread_title_overlays(
        &self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> [Option<AnyElement>; 2] {
        let header_menu = self.thread.as_ref().and_then(|open| {
            let thread = open.row.id;
            if !self.sidebar.read(cx).header_menu_for(thread) {
                return None;
            }
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.render_header_menu(thread, cx))
        });
        let dialog = if self.sidebar_open {
            None
        } else {
            self.sidebar
                .update(cx, |sidebar, cx| sidebar.render_overlay(window, cx))
        };
        [header_menu, dialog]
    }
}
