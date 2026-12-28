//! The section headers of the sidebar and their project and thread controls.

use std::rc::Rc;

use gpui::{AnyElement, ClickEvent, DragMoveEvent, ScrollHandle};
use ui::prelude::*;

use super::row_status::ActiveDescendants;
use super::sticky::{HeaderSurface, StickyHeader, pinned_header};
use super::{DraggedProject, EMPTY_SIDEBAR, ListActions, ROW_HEIGHT, Row, Sidebar};
use crate::sidebar_settings::{PROJECTS_GROUP, THREADS_GROUP};
use crate::style::{self, color};
use crate::thread_list::{self, Section, SectionKind};

impl Sidebar {
    /// The sections of the sidebar as `thread_list.*` groups and orders them, now.
    pub fn sections(&self) -> Vec<Section> {
        if self.history_open() {
            return thread_list::history_sections(
                &self.data,
                &self.settings.list,
                &self.host.runtime().local_now(),
            );
        }
        thread_list::sections(
            &self.data,
            &self.settings.list,
            self.kept_unread,
            self.selected,
            &self.host.runtime().local_now(),
        )
    }

    /// The scroll of the list on screen: the History's or the lists'.
    pub(super) const fn scroll(&self) -> &ScrollHandle {
        if self.history_open() {
            &self.history.scroll
        } else {
            &self.list_scroll
        }
    }

    pub(super) fn render_list(
        &self,
        rows: Vec<Row>,
        window_height: Pixels,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let rows: Rc<[Row]> = rows.into();
        let scroll = self.scroll().clone();
        let (hover_rows, drop_rows) = (Rc::clone(&rows), Rc::clone(&rows));
        let (hover_scroll, drop_scroll) = (scroll.clone(), scroll.clone());
        let covered = pinned_header(&rows, |row| row_span(&scroll, row)).map(|pinned| pinned.row);
        let activity = Rc::new(ActiveDescendants::new(
            &self.data,
            self.settings.list.subthreads,
        ));
        let list_id = if self.history_open() {
            "history-list"
        } else {
            "sidebar-list"
        };
        v_flex()
            .track_focus(&self.history.focus)
            .flex_1()
            .min_h_0()
            .when(self.history_open(), |list| {
                list.child(div().pt_1().child(self.render_history_header(cx)))
            })
            .child(
                list_frame()
                    .child(
                        v_flex()
                            .id(list_id)
                            .debug_selector(move || list_id.to_owned())
                            .flex_1()
                            .min_h_0()
                            .pt_1()
                            .overflow_y_scroll()
                            .track_scroll(&scroll)
                            .on_drag_move(cx.listener(
                                move |this, event: &DragMoveEvent<DraggedProject>, _, cx| {
                                    this.hover_project_drop(
                                        &hover_rows,
                                        &hover_scroll,
                                        event.event.position,
                                        cx,
                                    );
                                },
                            ))
                            .on_drop(cx.listener(
                                move |this, dragged: &DraggedProject, window, cx| {
                                    this.drop_project(
                                        dragged,
                                        &drop_rows,
                                        &drop_scroll,
                                        window.mouse_position(),
                                        cx,
                                    );
                                },
                            ))
                            .when(self.loaded && rows.is_empty(), |list| {
                                list.when(!self.history_open(), |list| {
                                    list.child(self.render_empty_header(window_height, cx))
                                })
                                .child(
                                    div()
                                        .debug_selector(|| "sidebar-empty-message".to_owned())
                                        .px_2()
                                        .child(
                                            Label::new(self.history_empty_message())
                                                .size(LabelSize::Small)
                                                .color(Color::Muted),
                                        ),
                                )
                            })
                            .children(rows.iter().cloned().enumerate().map(|(index, row)| {
                                let surface = if covered == Some(index) {
                                    HeaderSurface::Covered
                                } else {
                                    HeaderSurface::List
                                };
                                self.render_row(
                                    row,
                                    (surface, index == 0),
                                    window_height,
                                    &activity,
                                    cx,
                                )
                            })),
                    )
                    .child(StickyHeader {
                        sidebar: cx.entity(),
                        rows,
                        scroll,
                        activity,
                    })
                    .children(self.render_drop_line(cx)),
            )
    }

    pub(super) fn render_section(
        &self,
        group: &str,
        (label, tag): (String, Option<trama_core::TagColor>),
        kind: SectionKind,
        global: bool,
        (surface, first, window_height): (HeaderSurface, bool, Pixels),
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
        let selector = surface.selector(&format!("section-{group}"));
        h_flex()
            .id(SharedString::from(format!("section-{group}")))
            .debug_selector(move || selector)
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
            .when(surface != HeaderSurface::Covered, |header| {
                header.child(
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
            })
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

/// The top and the bottom of the row, from the top of the list, as last drawn.
pub(super) fn row_span(scroll: &ScrollHandle, row: usize) -> Option<(Pixels, Pixels)> {
    let bounds = scroll.bounds_for_item(row)?;
    // A wheel event moves the offset past the end until the next layout clamps it.
    let offset = scroll
        .offset()
        .y
        .max(-scroll.max_offset().y)
        .min(Pixels::ZERO);
    let from_top = offset - scroll.bounds().top();
    Some((bounds.top() + from_top, bounds.bottom() + from_top))
}

/// The box of the scrolled list, over which the sticky header and the drop line sit.
fn list_frame() -> Div {
    v_flex().relative().flex_1().min_h_0()
}
