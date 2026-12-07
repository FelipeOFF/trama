//! The search of the composer's Vim mode (#160, L38): `/` searches forward and `?` backward, from
//! the caret, through the whole document; ↩ moves the caret to the match and ⎋ leaves it where it
//! was. `n` repeats the last search and `N` repeats it the other way. An empty query repeats the
//! last one. The search wraps past either end of the document, ignores case, and matches the text
//! as typed.
//!
//! Zed's Vim searches through the buffer search bar of a workspace pane, which the composer does
//! not have, so the app binds the same keys to its own search. The reference has no Vim mode.

use editor::Editor;
use gpui::{Entity, Focusable as _};
use ui::prelude::*;

use super::ThreadView;
use crate::style::{self, color};
use crate::{ComposerNextMatch, ComposerPreviousMatch, ComposerSearch, ComposerSearchBackward};

/// The key context of the search field.
pub const VIM_SEARCH_CONTEXT: &str = "VimSearch";

/// What the composer says when the search found nothing, as Vim.
pub const PATTERN_NOT_FOUND: &str = "Pattern not found";

/// The search of the composer: the field while it is open, and the last query.
#[derive(Default)]
pub(super) struct VimSearch {
    field: Option<SearchField>,
    last: Option<(String, bool)>,
    /// The query the last search did not find.
    not_found: Option<String>,
}

struct SearchField {
    editor: Entity<Editor>,
    backwards: bool,
}

/// Where the query next matches the text, from the offset: the first match after it, or the
/// last before it when going backward, wrapping past the ends. Case is ignored.
pub fn find_match(text: &str, query: &str, from: usize, backwards: bool) -> Option<usize> {
    if query.is_empty() {
        return None;
    }
    let matches = text
        .char_indices()
        .map(|(at, _)| at)
        .filter(|&at| starts_with_ignoring_case(&text[at..], query));
    if backwards {
        let all: Vec<usize> = matches.collect();
        all.iter()
            .rev()
            .find(|&&at| at < from)
            .or_else(|| all.last())
            .copied()
    } else {
        let mut first = None;
        for at in matches {
            if at > from {
                return Some(at);
            }
            first.get_or_insert(at);
        }
        first
    }
}

fn starts_with_ignoring_case(text: &str, query: &str) -> bool {
    let mut text = text.chars().flat_map(char::to_lowercase);
    query
        .chars()
        .flat_map(char::to_lowercase)
        .all(|wanted| text.next() == Some(wanted))
}

impl ThreadView {
    pub(super) fn with_vim_search_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &ComposerSearch, window, cx| {
                this.open_vim_search(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ComposerSearchBackward, window, cx| {
                this.open_vim_search(true, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ComposerNextMatch, window, cx| {
                this.repeat_vim_search(false, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ComposerPreviousMatch, window, cx| {
                this.repeat_vim_search(true, window, cx);
            }))
    }

    /// Whether the search field is open, and whether it searches backward.
    pub fn vim_search_open(&self) -> Option<bool> {
        self.vim_search.field.as_ref().map(|field| field.backwards)
    }

    pub(super) fn vim_mode_changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if crate::vim_mode::enabled(cx) {
            return;
        }
        if let Some(field) = self.vim_search.field.take()
            && field.editor.focus_handle(cx).is_focused(window)
        {
            self.focus_composer(window, cx);
        }
        self.vim_search.not_found = None;
        cx.notify();
    }

    /// Opens the search field (`/`, or `?` backward), with the focus in it.
    pub fn open_vim_search(
        &mut self,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editor = cx.new(|cx| Editor::single_line(window, cx));
        window.focus(&editor.focus_handle(cx), cx);
        self.vim_search.field = Some(SearchField { editor, backwards });
        cx.notify();
    }

    /// Searches for the query typed, or the last one when nothing was typed (↩).
    fn confirm_vim_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = self.vim_search.field.take() else {
            return;
        };
        let typed = field.editor.read(cx).text(cx);
        let query = if typed.is_empty() {
            self.vim_search.last.take().map(|(query, _)| query)
        } else {
            Some(typed)
        };
        self.focus_composer(window, cx);
        if let Some(query) = query {
            self.search_composer(&query, field.backwards, window, cx);
            self.vim_search.last = Some((query, field.backwards));
        }
        cx.notify();
    }

    /// Closes the search field and leaves the caret where it was (⎋).
    fn cancel_vim_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vim_search.field = None;
        self.focus_composer(window, cx);
        cx.notify();
    }

    /// Repeats the last search (`n`), or the other way (`N`).
    fn repeat_vim_search(&mut self, reverse: bool, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((query, backwards)) = self.vim_search.last.clone() {
            self.search_composer(&query, backwards != reverse, window, cx);
            cx.notify();
        }
    }

    fn search_composer(
        &mut self,
        query: &str,
        backwards: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = self.transcript_text(cx);
        let from = self
            .selection_offsets(cx)
            .last()
            .map_or(0, |selection| selection.start.0);
        match find_match(&text, query, from, backwards) {
            Some(at) => {
                self.vim_search.not_found = None;
                self.move_caret_to(at, window, cx);
            }
            None => self.vim_search.not_found = Some(query.to_owned()),
        }
    }

    /// The search field over the bar while it is open, or the query the last search missed.
    pub(super) fn render_vim_search(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(field) = &self.vim_search.field {
            let (prompt, selector) = if field.backwards {
                ("?", "vim-search-backward")
            } else {
                ("/", "vim-search-forward")
            };
            return Some(
                h_flex()
                    .debug_selector(move || selector.to_owned())
                    .key_context(VIM_SEARCH_CONTEXT)
                    .on_action(cx.listener(|this, _: &::menu::Confirm, window, cx| {
                        this.confirm_vim_search(window, cx);
                    }))
                    .on_action(cx.listener(|this, _: &::menu::Cancel, window, cx| {
                        this.cancel_vim_search(window, cx);
                    }))
                    .px_3()
                    .py_1()
                    .gap_1()
                    .border_t_1()
                    .border_color(color(style::BORDER))
                    .child(Label::new(prompt).size(LabelSize::Small))
                    .child(div().flex_1().child(field.editor.clone()))
                    .into_any_element(),
            );
        }
        let query = self.vim_search.not_found.clone()?;
        Some(vim_message(
            "vim-search-not-found",
            format!("{PATTERN_NOT_FOUND}: {query}"),
        ))
    }
}

/// A message of Vim mode under the text, as Vim's message line: the search that found nothing,
/// in the composer and in a file tab (#204), or the command line that was not a command.
pub fn vim_message(selector: &'static str, message: String) -> AnyElement {
    div()
        .debug_selector(move || selector.to_owned())
        .flex_none()
        .px_3()
        .py_1()
        .child(
            Label::new(message)
                .size(LabelSize::Small)
                .color(Color::Error),
        )
        .into_any_element()
}

#[cfg(test)]
#[path = "vim_search_tests.rs"]
mod tests;
