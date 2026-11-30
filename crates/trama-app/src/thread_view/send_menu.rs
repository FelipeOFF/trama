//! The send button of the composer bar: Stop while a turn runs, and the menu its right click
//! opens, with the send keys and Send to Fork (L39).

use gpui::{Focusable as _, MouseButton, anchored, deferred};
use ui::prelude::*;

use super::ThreadView;
use crate::composer_settings::{self, modifier_label};
use crate::style::{self, color};

impl ThreadView {
    /// Chooses the send keys and keeps the choice in the settings.
    pub fn set_send_with_modifier(
        &mut self,
        value: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.send_with_modifier = value;
        self.send_menu_open = false;
        composer_settings::set_send_with_modifier(&self.settings_file, value);
        window.focus(&self.editor.focus_handle(cx), cx);
        cx.notify();
    }

    /// Opens or closes the menu of the send keys, as a right click on the send button does.
    pub fn toggle_send_menu(&mut self, cx: &mut Context<Self>) {
        self.send_menu_open = !self.send_menu_open;
        cx.notify();
    }

    pub(super) fn render_send_button(
        &self,
        running: bool,
        can_send: bool,
        cx: &Context<Self>,
    ) -> AnyElement {
        if running {
            return div()
                .debug_selector(|| "stop-button".to_owned())
                .child(
                    IconButton::new("send-stop-button", IconName::Stop)
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Error)
                        .tooltip(ui::Tooltip::text("Stop Generation"))
                        .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                )
                .into_any_element();
        }
        let send_color = if can_send {
            style::SEND_ENABLED
        } else {
            style::SEND_DISABLED
        };
        div()
            .id("send-button-area")
            .debug_selector(move || {
                format!(
                    "send-button-{}",
                    if can_send { "enabled" } else { "disabled" }
                )
            })
            .relative()
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| this.toggle_send_menu(cx)),
            )
            .child(
                IconButton::new("send-stop-button", IconName::Send)
                    .icon_size(IconSize::Small)
                    .icon_color(Color::Custom(color(send_color)))
                    .disabled(!can_send)
                    .on_click(cx.listener(|this, _, window, cx| this.send(window, cx))),
            )
            .when(self.send_menu_open, |this| {
                this.child(deferred(
                    anchored()
                        .anchor(gpui::Anchor::BottomRight)
                        .child(self.render_send_menu(cx)),
                ))
            })
            .into_any_element()
    }

    pub(super) fn render_send_menu(&self, cx: &Context<Self>) -> impl IntoElement {
        let option = |id: &'static str, label: &'static str, value: bool, checked: bool| {
            h_flex()
                .id(id)
                .debug_selector(move || id.to_owned())
                .px_2()
                .py_0p5()
                .gap_2()
                .rounded_sm()
                .cursor_pointer()
                .hover(|this| this.bg(color(style::ROW_HOVER)))
                .child(div().w(px(14.)).when(checked, |this| {
                    this.child(Icon::new(IconName::Check).size(IconSize::XSmall))
                }))
                .child(Label::new(label).size(LabelSize::Small))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.set_send_with_modifier(value, window, cx);
                }))
        };
        v_flex()
            .id("send-shortcut-menu")
            .debug_selector(|| "send-shortcut-menu".to_owned())
            .mb_1()
            .p_1()
            .min_w(px(160.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.send_menu_open = false;
                cx.notify();
            }))
            .child(
                div().px_2().py_0p5().child(
                    Label::new("Send Messages With")
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                ),
            )
            .child(option(
                "send-with-modifier",
                modifier_label(),
                true,
                self.send_with_modifier,
            ))
            .child(option(
                "send-with-enter",
                "↩",
                false,
                !self.send_with_modifier,
            ))
            .child(div().my_0p5().h_px().bg(color(style::BORDER_VARIANT)))
            .child(
                h_flex()
                    .id("send-to-fork")
                    .debug_selector(|| "send-to-fork".to_owned())
                    .px_2()
                    .py_0p5()
                    .gap_2()
                    .justify_between()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(
                        h_flex()
                            .gap_2()
                            .child(div().w(px(14.)))
                            .child(Label::new("Send to Fork").size(LabelSize::Small)),
                    )
                    .child(
                        Label::new(composer_settings::fork_label(self.send_with_modifier))
                            .size(LabelSize::Small)
                            .color(Color::Muted),
                    )
                    .on_click(cx.listener(|this, _, window, cx| this.send_to_fork(window, cx))),
            )
    }
}
