//! The sidebar title bar and History actions.

use super::{TITLE_BAR_HEIGHT, TRAFFIC_LIGHTS_WIDTH, TramaWindow};
use crate::ToggleCommandPalette;
use crate::sidebar::{ActivateNextThread, ActivatePreviousThread, ToggleThreadHistory};
use crate::style::{self, color};
use ui::prelude::*;

impl TramaWindow {
    pub(super) fn history_actions(element: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        element
            .on_action(cx.listener(|this, _: &ToggleThreadHistory, window, cx| {
                this.toggle_thread_history(window, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivateNextThread, _, cx| {
                this.navigate_history(true, cx);
            }))
            .on_action(cx.listener(|this, _: &ActivatePreviousThread, _, cx| {
                this.navigate_history(false, cx);
            }))
    }

    fn navigate_history(&self, forward: bool, cx: &mut Context<Self>) {
        if !self.sidebar_open || !self.sidebar.read(cx).history_open() {
            cx.propagate();
            return;
        }
        self.sidebar.update(cx, |sidebar, cx| {
            sidebar.activate_adjacent_history_row(forward, cx);
        });
    }

    /// Shows the History view of the sidebar, or the lists again (⌘Y and the clock of the title
    /// bar, #217). With the sidebar hidden, it opens the sidebar on the History.
    pub fn toggle_thread_history(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let had_focus = self.sidebar.read(cx).history_contains_focus(window, cx);
        let open = !(self.sidebar_open && self.sidebar.read(cx).history_open());
        if open && !self.sidebar_open {
            self.sidebar_open = true;
        }
        self.sidebar
            .update(cx, |sidebar, cx| sidebar.set_history_open(open, cx));
        if !open && had_focus {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn render_sidebar_title_bar(&self, cx: &Context<Self>) -> impl IntoElement {
        let inbox_open = self.inbox_open;
        let palette_open = self.palette.is_some();
        let history_open = self.sidebar.read(cx).history_open();
        let history_label = if history_open {
            "Hide Thread History"
        } else {
            "Show Thread History"
        };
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
                    // The History view of the sidebar (#217), lit while it is open.
                    .child(
                        div()
                            .debug_selector(|| "thread-list-history".to_owned())
                            .child(
                                icon("thread-list-history", IconName::Clock)
                                    .aria_label(history_label)
                                    .toggle_state(history_open)
                                    .tooltip(move |_, cx| {
                                        ui::Tooltip::for_action(
                                            history_label,
                                            &ToggleThreadHistory,
                                            cx,
                                        )
                                    })
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.toggle_thread_history(window, cx);
                                    })),
                            ),
                    )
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
}
