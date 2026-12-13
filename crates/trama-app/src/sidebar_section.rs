//! The section headers of the sidebar and their project and thread controls.

use gpui::{AnyElement, ClickEvent};
use ui::prelude::*;

use super::{EMPTY_SIDEBAR, ListActions, ROW_HEIGHT, Sidebar};
use crate::sidebar_settings::{PROJECTS_GROUP, THREADS_GROUP};
use crate::style::{self, color};
use crate::thread_list::SectionKind;

impl Sidebar {
    pub(super) fn render_section(
        &self,
        group: &str,
        (label, tag): (String, Option<trama_core::TagColor>),
        kind: SectionKind,
        global: bool,
        (first, window_height): (bool, Pixels),
        cx: &Context<Self>,
    ) -> AnyElement {
        let creates = match kind {
            SectionKind::Projects => Some(PROJECTS_GROUP),
            SectionKind::Threads => Some(THREADS_GROUP),
            _ if global => Some(THREADS_GROUP),
            _ => None,
        };
        let is_folded = self.settings.is_collapsed(group);
        let hover = format!("section-header-{group}");
        let folded = group.to_owned();
        h_flex()
            .id(SharedString::from(format!("section-{group}")))
            .debug_selector({
                let group = group.to_owned();
                move || format!("section-{group}")
            })
            .group(hover.clone())
            .h(px(ROW_HEIGHT))
            .when(!first, |this| this.mt(px(6.)))
            .pl(px(9.))
            .pr_1()
            .justify_between()
            .cursor_pointer()
            .child(
                h_flex()
                    .gap_1p5()
                    .when_some(tag, |this, tag| {
                        this.child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .bg(color(style::tag_color(tag))),
                        )
                    })
                    .child(Label::new(label).color(Color::Muted))
                    .when(kind == SectionKind::Projects, |this| {
                        this.child(
                            div()
                                .debug_selector(|| "section-projects-chevron".to_owned())
                                .child(
                                    Icon::new(if is_folded {
                                        IconName::ChevronRight
                                    } else {
                                        IconName::ChevronDown
                                    })
                                    .size(IconSize::XSmall)
                                    .color(Color::Muted),
                                ),
                        )
                    }),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .when_some(ListActions::of(group), |this, actions| {
                        this.child(self.render_list_actions(actions, hover.clone(), cx))
                    })
                    .when_some(creates, |this, group| {
                        this.child(self.render_new_thread_button(
                            group,
                            Some(hover.clone()),
                            window_height * 0.75,
                            cx,
                        ))
                    })
                    .when(global, |this| {
                        this.child(self.render_filter_button(
                            Some(hover.clone()),
                            window_height,
                            cx,
                        ))
                        .child(self.render_add_project_button(Some(hover), cx))
                    }),
            )
            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.toggle_group(&folded, cx);
            }))
            .into_any_element()
    }

    pub(super) fn render_empty_header(
        &self,
        window_height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        h_flex()
            .h(px(ROW_HEIGHT))
            .pr_1()
            .justify_end()
            .child(self.render_filter_button(None, window_height, cx))
            .child(self.render_add_project_button(None, cx))
            .child(self.render_new_thread_button(EMPTY_SIDEBAR, None, window_height * 0.75, cx))
    }
}
