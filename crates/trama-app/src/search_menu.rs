//! A menu with a search field on top (#160), as the reference's pickers.
//!
//! "Search projects…" in "Add Project to Thread" and the search of the model selector use it.
//! Typing filters the rows, ↑ and ↓
//! move the selection over the rows that can be chosen, ↩ chooses the selected one, and ⎋ closes
//! the menu. A click chooses a row too.
//!
//! Zed's `picker` keeps its size in Zed's own database, which the app does not open, so the app
//! has this smaller menu of its own.

use std::cmp::Reverse;

use editor::{Editor, EditorEvent};
use gpui::{
    AnyElement, App, ClickEvent, Context, DismissEvent, Entity, EventEmitter, FocusHandle,
    Focusable, ScrollHandle, Subscription, Window,
};
use ui::prelude::*;

use crate::style::{self, color};

/// The key context of the menu.
pub const SEARCH_MENU_CONTEXT: &str = "SearchMenu";

/// Fuzzy match order for a search menu. An empty query keeps the delegate's order.
pub(crate) fn search_rank(query: &str, name: &str) -> Option<(Reverse<i32>, usize)> {
    if query.is_empty() {
        return Some((Reverse(0), 0));
    }
    trama_fuzzy::score(query, name).map(|score| (Reverse(score), name.chars().count()))
}

/// What a search menu lists and does.
pub trait SearchMenuDelegate: 'static {
    /// The text of the empty search field.
    fn placeholder(&self) -> &'static str;
    /// Lists the rows that match the query.
    fn update(&mut self, query: &str, cx: &App);
    /// How many rows the menu shows.
    fn row_count(&self) -> usize;
    /// Whether the row can be chosen; a header or a note cannot.
    fn selectable(&self, row: usize) -> bool;
    /// Identifies a selectable row across reloads that can reorder the results.
    fn row_key(&self, row: usize) -> std::ffi::OsString {
        row.to_string().into()
    }
    /// The row the menu selects when its rows change, if it can be chosen.
    fn preferred(&self) -> Option<usize> {
        None
    }
    fn render_row(&self, row: usize, selected: bool) -> AnyElement;
    /// Chooses the row; the menu closes after.
    fn confirm(&mut self, row: usize, window: &mut Window, cx: &mut App);
    /// What the menu shows above the search field.
    fn render_header(&self) -> Option<AnyElement> {
        None
    }
    /// Whether the last row stays visible below the scrollable results.
    fn pinned_footer(&self) -> bool {
        false
    }
    /// How many of the last rows stay visible below the scrollable results; a menu with more
    /// than one says so, as the header's "Open Git Project…" and "Clone Git Project…" (#216).
    fn footer_rows(&self) -> usize {
        usize::from(self.pinned_footer())
    }
}

/// The menu: the search field, the rows and the selected one.
pub struct SearchMenu<D: SearchMenuDelegate> {
    delegate: D,
    editor: Entity<Editor>,
    selected: Option<usize>,
    scroll: ScrollHandle,
    _query: Subscription,
    /// What the delegate follows to list its rows again.
    observers: Vec<Subscription>,
}

impl<D: SearchMenuDelegate> std::fmt::Debug for SearchMenu<D> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchMenu")
            .field("rows", &self.delegate.row_count())
            .field("selected", &self.selected)
            .finish_non_exhaustive()
    }
}

impl<D: SearchMenuDelegate> EventEmitter<DismissEvent> for SearchMenu<D> {}

impl<D: SearchMenuDelegate> Focusable for SearchMenu<D> {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.editor.focus_handle(cx)
    }
}

impl<D: SearchMenuDelegate> SearchMenu<D> {
    /// The menu, with the rows of the empty query and the focus in its field. The popover that
    /// opens it gives the focus back when it closes.
    pub fn new(mut delegate: D, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let editor = cx.new(|cx| {
            let mut editor = Editor::single_line(window, cx);
            editor.set_placeholder_text(delegate.placeholder(), window, cx);
            editor
        });
        window.focus(&editor.focus_handle(cx), cx);
        let query = cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| {
            if matches!(event, EditorEvent::BufferEdited) {
                this.refresh(cx);
            }
        });
        delegate.update("", cx);
        let mut this = Self {
            delegate,
            editor,
            selected: None,
            scroll: ScrollHandle::new(),
            _query: query,
            observers: Vec::new(),
        };
        this.select_first();
        this
    }

    pub const fn delegate(&self) -> &D {
        &self.delegate
    }

    /// Keeps the subscription while the menu is open, as one that lists the rows again.
    pub fn keep(&mut self, subscription: Subscription) {
        self.observers.push(subscription);
    }

    /// The query typed in the field.
    pub fn query(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx)
    }

    /// Lists the rows again for the query, as when the rows the delegate reads changed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let query = self.query(cx).split_whitespace().collect::<String>();
        self.delegate.update(&query, cx);
        self.select_first();
        cx.notify();
    }

    /// Lists the rows again for the same query, as when the rows the delegate reads were read
    /// again, keeping the row the person selected while it can still be chosen; the arrows she
    /// pressed before the rows came back are not undone.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let selected = self.selected.map(|row| self.delegate.row_key(row));
        let query = self.query(cx).split_whitespace().collect::<String>();
        self.delegate.update(&query, cx);
        let kept = selected.and_then(|key| {
            (0..self.delegate.row_count())
                .find(|row| self.delegate.selectable(*row) && self.delegate.row_key(*row) == key)
        });
        match kept {
            Some(row) => {
                self.selected = Some(row);
                if row < self.results_count() {
                    self.scroll.scroll_to_item(row);
                }
            }
            None => self.select_first(),
        }
        cx.notify();
    }

    /// The row the menu has selected.
    pub const fn selected(&self) -> Option<usize> {
        self.selected
    }

    fn select_first(&mut self) {
        let results = self.results_count();
        self.selected = self
            .delegate
            .preferred()
            .filter(|row| self.delegate.selectable(*row))
            .or_else(|| (0..results).find(|row| self.delegate.selectable(*row)));
        self.scroll.scroll_to_item(self.selected.unwrap_or(0));
    }

    fn results_count(&self) -> usize {
        self.delegate.row_count() - self.delegate.footer_rows()
    }

    /// Selects the next row that can be chosen (↓), or the one before (↑).
    pub fn select_next(&mut self, forward: bool, cx: &mut Context<Self>) {
        let count = self.delegate.row_count();
        let next = match (self.selected, forward) {
            (Some(row), true) => (row + 1..count).find(|row| self.delegate.selectable(*row)),
            (Some(row), false) => (0..row).rev().find(|row| self.delegate.selectable(*row)),
            (None, _) => (0..count).find(|row| self.delegate.selectable(*row)),
        };
        if let Some(row) = next {
            self.selected = Some(row);
            if row < self.results_count() {
                self.scroll.scroll_to_item(row);
            }
            cx.notify();
        }
    }

    fn confirm(&mut self, row: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = row.filter(|row| self.delegate.selectable(*row)) else {
            return;
        };
        self.delegate.confirm(row, window, cx);
        cx.emit(DismissEvent);
    }

    fn render_rows(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        (0..self.delegate.row_count())
            .map(|row| {
                let selected = self.selected == Some(row);
                let element = self.delegate.render_row(row, selected);
                if !self.delegate.selectable(row) {
                    return element;
                }
                div()
                    .id(("search-menu-row", row))
                    .cursor_pointer()
                    .rounded_sm()
                    .when(selected, |this| this.bg(color(style::ROW_SELECTED)))
                    .hover(|this| this.bg(color(style::ROW_HOVER)))
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.confirm(Some(row), window, cx);
                    }))
                    .child(element)
                    .into_any_element()
            })
            .collect()
    }
}

impl<D: SearchMenuDelegate> Render for SearchMenu<D> {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = self.render_rows(cx);
        let header = self.delegate.render_header();
        let footer = rows.split_off(rows.len() - self.delegate.footer_rows().min(rows.len()));
        v_flex()
            .key_context(SEARCH_MENU_CONTEXT)
            .on_action(cx.listener(|this, _: &menu::SelectNext, _, cx| {
                this.select_next(true, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::SelectPrevious, _, cx| {
                this.select_next(false, cx);
            }))
            .on_action(cx.listener(|this, _: &menu::Confirm, window, cx| {
                this.confirm(this.selected, window, cx);
            }))
            .on_action(cx.listener(|_, _: &menu::Cancel, _, cx| cx.emit(DismissEvent)))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .w(px(300.))
            .occlude()
            .rounded_md()
            .bg(color(style::ELEMENT_BACKGROUND))
            .border_1()
            .border_color(color(style::BORDER_VARIANT))
            .text_color(color(style::TEXT))
            .children(header)
            .child(
                div()
                    .px_2()
                    .py_1p5()
                    .border_b_1()
                    .border_color(color(style::BORDER_VARIANT))
                    .child(self.editor.clone()),
            )
            .child(
                v_flex()
                    .id("search-menu-rows")
                    .debug_selector(|| "search-menu-rows".to_owned())
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p_1()
                    .children(rows),
            )
            .children(footer)
    }
}
