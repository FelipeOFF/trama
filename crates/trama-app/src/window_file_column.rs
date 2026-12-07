//! The thread, the file pane and the right-side drawer side by side (#201), as the reference's
//! `RightSideLayout`.
//!
//! The divider between the thread and the pane sets the thread's width (`resize_thread`): while
//! dragging, a pane narrower than `FOLD_BELOW` folds into the rail; on the release
//! (`finish_thread_pane_resize`), a folded pane leaves the thread as wide as before the drag, with
//! the focus, and nothing is kept, while a pane that did not fold keeps the thread's width for the
//! thread. A double click on the divider gives the thread back its automatic width. The rail, as
//! the reference's `folded_file_pane_rail`, shows the pane again (`reveal_file_pane`), as opening a
//! file or focusing a split does. The window's width decides what fits (`fit_to_window_width`).

use gpui::{ClickEvent, DragMoveEvent, Entity, Focusable as _, MouseButton, MouseUpEvent};
use ui::{Tooltip, prelude::*};

use super::{TITLE_BAR_HEIGHT, TramaWindow};
use crate::file_pane::FilePane;
use crate::right_side_layout::{
    MIN_FILE_PANE_WIDTH, MIN_THREAD_WIDTH, RAIL_WIDTH, Surfaces, ThreadResize, fit, resize_thread,
    thread_width,
};
use crate::style::{self, color};

/// The rail's tooltip, as the reference's.
pub const SHOW_PANE: &str = "Show Pane";

/// The divider between the thread and the file pane, being dragged.
#[derive(Debug, Clone, Copy)]
pub(super) struct DraggedThreadDivider;

impl Render for DraggedThreadDivider {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// What shows right of the sidebar, and how wide.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct RightSide {
    pub(super) surfaces: Surfaces,
    /// Whether the folded pane's rail shows.
    pub(super) rail: bool,
    pub(super) zoomed: bool,
    /// The thread's width beside the pane; none for the automatic one.
    pub(super) thread_width: Option<f32>,
}

impl TramaWindow {
    /// The room right of the sidebar, in pixels.
    fn right_room(&self, window: &Window, cx: &App) -> f32 {
        let viewport = f32::from(window.viewport_size().width);
        if self.sidebar_open {
            viewport - self.sidebar.read(cx).width()
        } else {
            viewport
        }
    }

    /// What fits right of the sidebar.
    pub(super) fn right_side(&self, window: &Window, cx: &App) -> RightSide {
        let room = self.right_room(window, cx);
        let pane = self.nonempty_file_pane(cx).map(|pane| pane.read(cx));
        let zoomed = pane.is_some_and(FilePane::is_zoomed);
        let dragged_fold = self.thread_drag.is_some_and(|drag| drag.folds);
        let open = pane.is_some_and(|pane| !pane.is_folded()) && !dragged_fold;
        // As the reference's, the drawer counts with its minimum width.
        let drawer = self
            .shows_drawer(cx)
            .then_some(crate::right_drawer::MIN_WIDTH);
        let surfaces = fit(room, drawer, open || zoomed, zoomed);
        let rail = pane.is_some() && !surfaces.file_pane;
        let thread_room = room
            - if surfaces.drawer {
                self.drawer.width()
            } else {
                0.
            };
        let thread_width = (surfaces.file_pane && !zoomed)
            .then(|| {
                self.thread_drag
                    .map(|drag| drag.width)
                    .or_else(|| pane.and_then(FilePane::thread_width))
            })
            .flatten()
            .map(|width| thread_width(width, thread_room));
        RightSide {
            surfaces,
            rail,
            zoomed,
            thread_width,
        }
    }

    /// "Show Pane", and whatever needs the pane, as the reference's `reveal_file_pane`: the pane
    /// unfolds, and the window grows when it lacks the room for the thread and the pane.
    pub(super) fn reveal_file_pane(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pane) = self.file_pane().cloned() else {
            return;
        };
        pane.update(cx, |pane, cx| {
            pane.reveal();
            cx.notify();
        });
        let needed = MIN_THREAD_WIDTH + MIN_FILE_PANE_WIDTH;
        let lacking = needed - self.right_room(window, cx);
        if lacking > 0. && !pane.read(cx).is_zoomed() {
            let size = window.bounds().size;
            window.resize(gpui::size(size.width + px(lacking), size.height));
        }
        cx.notify();
    }

    /// The handlers of the divider's drag, on the window: the drag follows the pointer, and the
    /// release finishes it.
    pub(super) fn thread_divider_handlers(element: gpui::Div, cx: &Context<Self>) -> gpui::Div {
        element
            .on_drag_move(cx.listener(
                |this, event: &DragMoveEvent<DraggedThreadDivider>, window, cx| {
                    let left = if this.sidebar_open {
                        this.sidebar.read(cx).width()
                    } else {
                        0.
                    };
                    let drawer = if this.right_side(window, cx).surfaces.drawer {
                        this.drawer.width()
                    } else {
                        0.
                    };
                    let room = this.right_room(window, cx) - drawer;
                    let pointer = f32::from(event.event.position.x) - left;
                    this.thread_drag = Some(resize_thread(pointer, room));
                    cx.notify();
                },
            ))
            .capture_any_mouse_up(cx.listener(|this, event: &MouseUpEvent, window, cx| {
                if event.button == MouseButton::Left {
                    this.finish_thread_resize(window, cx);
                }
            }))
    }

    /// The release of the divider, as the reference's `finish_thread_pane_resize`.
    fn finish_thread_resize(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ThreadResize { width, folds }) = self.thread_drag.take() else {
            return;
        };
        let Some(pane) = self.nonempty_file_pane(cx).cloned() else {
            return;
        };
        if folds {
            let focused = pane.read(cx).focus_handle(cx).contains_focused(window, cx);
            pane.update(cx, |pane, cx| {
                pane.fold();
                cx.notify();
            });
            if focused && let Some(view) = self.thread_view() {
                let focus = view.read(cx).editor().focus_handle(cx);
                window.focus(&focus, cx);
            }
        } else {
            pane.update(cx, |pane, cx| pane.set_thread_width(Some(width), cx));
        }
        cx.notify();
    }

    /// A double click on the divider: the thread's automatic width, with the pane unfolded.
    fn reset_thread_width(&self, cx: &mut Context<Self>) {
        if let Some(pane) = self.nonempty_file_pane(cx).cloned() {
            pane.update(cx, |pane, cx| {
                pane.reveal();
                pane.set_thread_width(None, cx);
            });
        }
    }

    /// The file pane's column, with the divider on its left edge.
    pub(super) fn render_file_column(pane: Entity<FilePane>, cx: &Context<Self>) -> AnyElement {
        let zoomed = pane.read(cx).is_zoomed();
        div()
            .relative()
            .h_full()
            .flex_1()
            .min_w_0()
            .border_l_1()
            .border_color(color(style::BORDER_VARIANT))
            .child(pane)
            .when(!zoomed, |this| {
                this.child(
                    div()
                        .id("file-column-resize-handle")
                        .debug_selector(|| "file-column-resize-handle".to_owned())
                        .absolute()
                        .top_0()
                        .left(px(-3.))
                        .w(px(6.))
                        .h_full()
                        .cursor_col_resize()
                        .on_drag(DraggedThreadDivider, |dragged, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| *dragged)
                        })
                        .on_click(cx.listener(|this, event: &ClickEvent, _, cx| {
                            if event.click_count() >= 2 {
                                this.reset_thread_width(cx);
                            }
                        })),
                )
            })
            .into_any_element()
    }

    /// The folded pane's rail, as the reference's `folded_file_pane_rail`: 12 px wide, with the
    /// title bar's strip on top, and "Show Pane" on hover.
    pub(super) fn render_rail(cx: &Context<Self>) -> AnyElement {
        div()
            .id("folded-file-pane-rail")
            .debug_selector(|| "folded-file-pane-rail".to_owned())
            .h_full()
            .w(px(RAIL_WIDTH))
            .flex_none()
            .border_l_1()
            .border_color(color(style::BORDER_VARIANT))
            .bg(color(style::CONTENT_BACKGROUND).opacity(0.8))
            .cursor_pointer()
            .tooltip(Tooltip::text(SHOW_PANE))
            .child(
                div()
                    .h(px(TITLE_BAR_HEIGHT))
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(color(style::TITLE_BAR_BACKGROUND))
                    .border_b_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(
                        Icon::new(IconName::ChevronLeft)
                            .size(IconSize::Small)
                            .color(Color::Custom(color(style::TEXT_MUTED).opacity(0.75))),
                    ),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                this.reveal_file_pane(window, cx);
                if let Some(pane) = this.file_pane().cloned() {
                    let focus = pane.read(cx).focus_handle(cx);
                    window.focus(&focus, cx);
                }
            }))
            .into_any_element()
    }
}
