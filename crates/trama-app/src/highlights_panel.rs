//! The Highlights panel of the right-side drawer (#149, L34).
//!
//! It lists the Destaques of the open thread, the newest first, each with its note. A click
//! selects the excerpt in the transcript and scrolls to it; a right click offers "Delete
//! Highlight". With the focus, the keys of the reference's `HighlightsPanel` context move over the
//! list and preview the selected excerpt (#160): ↓ or ^N and ↑ or ^P go around at the ends, as in
//! the Inbox (#180), Home and End jump to the edges, and ↩ moves focus to the excerpt.
//!
//! No image of the reference shows the panel open, so it follows the look of the other panels:
//! rows on the content background, the hovered one a little lighter.

use gpui::{
    Entity, FocusHandle, Focusable, MouseButton, ScrollHandle, Subscription, anchored, deferred,
};
use trama_core::{Highlight, HighlightId};
use ui::prelude::*;

use crate::style::{self, color};
use crate::thread_view::ThreadView;
use crate::{
    OpenHighlight, SelectFirstHighlight, SelectLastHighlight, SelectNextHighlight,
    SelectPreviousHighlight,
};

/// The reference's description of the panel's button.
pub const HIGHLIGHTS_DESCRIPTION: &str = "Shows or hides the conversation's saved text and notes.";
pub const EMPTY_TITLE: &str = "No Highlights";
pub const EMPTY_HINT: &str = "Select text in the conversation and choose Highlight Selection.";

/// The panel, for the thread the window shows.
pub struct HighlightsPanel {
    view: Option<Entity<ThreadView>>,
    /// The highlight a right click opened the menu of, and where.
    menu: Option<(HighlightId, gpui::Point<Pixels>)>,
    /// The highlight the keys moved to, which ↩ opens.
    selected: Option<HighlightId>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    observer: Option<Subscription>,
}

impl Focusable for HighlightsPanel {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl std::fmt::Debug for HighlightsPanel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HighlightsPanel")
            .field("menu", &self.menu.map(|(highlight, _)| highlight))
            .finish_non_exhaustive()
    }
}

impl HighlightsPanel {
    /// The panel without a thread.
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            view: None,
            menu: None,
            selected: None,
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            observer: None,
        }
    }

    /// The highlight the keys selected, if it is still listed.
    pub fn selected(&self, cx: &App) -> Option<HighlightId> {
        self.selected
            .filter(|selected| self.highlights(cx).iter().any(|kept| kept.id == *selected))
    }

    /// Moves the selection within the list, from the last to the first and back. Without a
    /// selection, either direction starts at the first.
    fn select_by(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let highlights = self.highlights(cx);
        let count = highlights.len();
        let at = highlights
            .iter()
            .position(|highlight| Some(highlight.id) == self.selected);
        let next = match (at, forward) {
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
            (None, _) => 0,
        };
        self.select_entry(next, window, cx);
    }

    /// Selects the first highlight, or the last with `last`.
    fn select_edge(&mut self, last: bool, window: &mut Window, cx: &mut Context<Self>) {
        let index = if last {
            self.highlights(cx).len().saturating_sub(1)
        } else {
            0
        };
        self.select_entry(index, window, cx);
    }

    fn select_entry(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(highlight) = self.highlights(cx).get(index).map(|entry| entry.id) else {
            return;
        };
        self.selected = Some(highlight);
        self.scroll.scroll_to_item(index);
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| {
                view.reveal_highlight(highlight, false, window, cx);
            });
        }
        cx.notify();
    }

    /// Opens the selected highlight in the transcript.
    fn open_selected(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.selected(cx) {
            self.reveal(selected, window, cx);
        }
    }

    /// Shows the highlights of the thread of the view, or none without a thread.
    pub fn set_view(&mut self, view: Option<Entity<ThreadView>>, cx: &mut Context<Self>) {
        if self.view == view {
            return;
        }
        self.observer = view.as_ref().map(|view| {
            let store = view.read(cx).store().clone();
            cx.observe(&store, |_, _, cx| cx.notify())
        });
        self.view = view;
        self.menu = None;
        self.selected = None;
        self.scroll = ScrollHandle::new();
        cx.notify();
    }

    /// The highlights listed, the newest first.
    pub fn highlights<'a>(&self, cx: &'a App) -> &'a [Highlight] {
        self.view
            .as_ref()
            .map_or(&[], |view| view.read(cx).store().read(cx).highlights())
    }

    /// Jumps to the highlight in the transcript.
    pub fn reveal(&mut self, highlight: HighlightId, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        self.selected = Some(highlight);
        if let Some(view) = &self.view {
            view.update(cx, |view, cx| {
                view.reveal_highlight(highlight, true, window, cx);
            });
        }
        cx.notify();
    }

    /// "Delete Highlight".
    pub fn delete(&mut self, highlight: HighlightId, cx: &mut Context<Self>) {
        self.menu = None;
        if let Some(view) = &self.view {
            let store = view.read(cx).store().clone();
            store.update(cx, |store, cx| store.delete_highlight(highlight, cx));
        }
        cx.notify();
    }

    fn render_entry(highlight: &Highlight, selected: bool, cx: &Context<Self>) -> impl IntoElement {
        let id = highlight.id;
        let selector = format!("highlight-{id}");
        v_flex()
            .id(SharedString::from(selector.clone()))
            .debug_selector(move || selector)
            .flex_none()
            .when(selected, |this| {
                this.bg(color(style::ROW_HOVER))
                    .child(div().debug_selector(move || format!("highlight-{id}-selected")))
            })
            .px_2()
            .py_1p5()
            .gap_1()
            .rounded_sm()
            .cursor_pointer()
            .hover(|this| this.bg(color(style::ROW_HOVER)))
            .child(
                h_flex()
                    .gap_1p5()
                    .items_start()
                    .child(
                        div()
                            .w(px(2.))
                            .h(px(16.))
                            .flex_none()
                            .rounded_sm()
                            .bg(color(style::HIGHLIGHT_BORDER)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .line_clamp(3)
                            .text_color(color(style::TEXT))
                            .child(highlight.excerpt.clone()),
                    ),
            )
            .when_some(highlight.note.clone(), |this, note| {
                let selector = format!("highlight-note-{id}");
                this.child(
                    div()
                        .debug_selector(move || selector)
                        .pl(px(8.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .line_clamp(3)
                        .text_color(color(style::TEXT_MUTED))
                        .child(note),
                )
            })
            .on_click(cx.listener(move |this, _, window, cx| this.reveal(id, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    this.menu = Some((id, event.position));
                    cx.notify();
                }),
            )
    }

    fn render_menu(highlight: HighlightId, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .id("highlight-menu")
            .debug_selector(|| "highlight-menu".to_owned())
            .p_1()
            .min_w(px(160.))
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.menu = None;
                cx.notify();
            }))
            .child(
                div()
                    .id("highlight-menu-delete")
                    .debug_selector(|| "highlight-menu-delete".to_owned())
                    .px_2()
                    .py_0p5()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .child(Label::new("Delete Highlight").size(LabelSize::Small))
                    .on_click(cx.listener(move |this, _, _, cx| this.delete(highlight, cx))),
            )
    }
}

fn render_empty() -> impl IntoElement {
    v_flex()
        .debug_selector(|| "highlights-empty".to_owned())
        .px_3()
        .py_2()
        .gap_1()
        .child(Label::new(EMPTY_TITLE).size(LabelSize::Small))
        .child(
            Label::new(EMPTY_HINT)
                .size(LabelSize::XSmall)
                .color(Color::Muted),
        )
}

impl Render for HighlightsPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let selected = self.selected(cx);
        let entries: Vec<_> = self
            .highlights(cx)
            .iter()
            .map(|highlight| {
                Self::render_entry(highlight, selected == Some(highlight.id), cx).into_any_element()
            })
            .collect();
        v_flex()
            .id("highlights-panel")
            .debug_selector(|| "highlights-panel".to_owned())
            .key_context("HighlightsPanel")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &SelectNextHighlight, window, cx| {
                this.select_by(true, window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &SelectPreviousHighlight, window, cx| {
                    this.select_by(false, window, cx);
                }),
            )
            .on_action(cx.listener(|this, _: &SelectFirstHighlight, window, cx| {
                this.select_edge(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &SelectLastHighlight, window, cx| {
                this.select_edge(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &OpenHighlight, window, cx| {
                this.open_selected(window, cx);
            }))
            .size_full()
            .p_1()
            .gap_0p5()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .when(entries.is_empty(), |this| this.child(render_empty()))
            .children(entries)
            .when_some(self.menu, |this, (highlight, position)| {
                this.child(deferred(
                    anchored()
                        .position(position)
                        .child(Self::render_menu(highlight, cx)),
                ))
            })
    }
}
