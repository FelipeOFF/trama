//! The comments on the review diff (#208, L138), as the reference's `DiffView`: ⇧↑ and ⇧↓ select
//! lines from the cursor, and ⌥⌘M comments on them, or on the cursor's line. The comment joins the
//! thread's stack of comments not sent (#196), and the agent reads the selected lines with their
//! numbers and their `+`, `-` or ` ` prefix. The cards of the comments, being written or delivered
//! with the agent's replies, show under the last line they are about, while "Show Comments" is on.
//! In a card, the keys are the comment's, as the reference's `CommentCursor` context.

use std::collections::HashMap;

use gpui::{Focusable as _, WeakEntity};
use trama_core::{ExcerptLine, FileExcerpt, TextPoint};
use ui::prelude::*;

use super::{DiffFile, DiffRow, DiffTab, GUTTER_WIDTH, ROW_HEIGHT};
use crate::diff_rows::{Line, LineKind};
use crate::thread_view::{
    FileCommentCard, FileCommentLayout, ThreadView, card_width, file_comment_cards, render_card,
};

/// The key context while the focus is in a comment's card, as the reference's.
pub const COMMENT_CURSOR_CONTEXT: &str = "CommentCursor";

/// The diff lines before and after the selection that the agent reads with it.
const CONTEXT_LINES: usize = 3;

/// The tab's comments: the thread's view that holds them, their cards, and where the selection
/// started.
#[derive(Default)]
pub(super) struct DiffComments {
    view: Option<WeakEntity<ThreadView>>,
    pub(super) cards: Vec<FileCommentCard>,
    laid_out: Vec<FileCommentLayout>,
    /// The row the selection started on, when the person selects lines.
    pub(super) anchor: Option<usize>,
    /// The rows' width the cards were laid out for.
    width: Pixels,
}

impl DiffTab {
    /// The thread's view, whose comments the tab shows and joins.
    pub(crate) fn set_comment_view(
        &mut self,
        view: Option<WeakEntity<ThreadView>>,
        cx: &mut Context<Self>,
    ) {
        self.comments.view = view;
        self.sync_comments(cx);
    }

    /// Lays the rows out again when the comments' cards changed.
    pub(super) fn sync_comments(&mut self, cx: &mut Context<Self>) {
        let cards = self
            .comments
            .view
            .as_ref()
            .and_then(WeakEntity::upgrade)
            .map(|view| {
                file_comment_cards(&view, cx)
                    .into_iter()
                    .filter(|card| card.excerpt.diff.is_some())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let width = self.card_width();
        let laid_out: Vec<_> = cards.iter().map(|card| card.signature(width, cx)).collect();
        if laid_out == self.comments.laid_out {
            return;
        }
        self.comments.laid_out = laid_out;
        self.comments.cards = cards;
        self.layout_keeping_cursor(cx);
        cx.notify();
    }

    /// The comments' cards under each line, by the file's index and the line's place.
    pub(super) fn cards_by_line(&self) -> HashMap<(usize, usize), Vec<usize>> {
        let mut by_line: HashMap<(usize, usize), Vec<usize>> = HashMap::new();
        if !self.comments_shown {
            return by_line;
        }
        for (index, card) in self.comments.cards.iter().enumerate() {
            let excerpt = &card.excerpt;
            let Some(file) = self.files.iter().position(|file| {
                file.root.to_string_lossy() == excerpt.root
                    && file.diff.path.to_string_lossy() == excerpt.path
            }) else {
                continue;
            };
            let Some(last) = excerpt.lines.iter().rfind(|line| line.selected) else {
                continue;
            };
            let found = self.files[file]
                .lines
                .iter()
                .position(|line| number_and_prefix(line) == (last.number, last.prefix));
            if let Some(line) = found {
                by_line.entry((file, line)).or_default().push(index);
            }
        }
        by_line
    }

    /// The rows the card takes.
    pub(super) fn card_rows(&self, card: usize, cx: &App) -> u32 {
        let width = self.card_width();
        self.comments
            .cards
            .get(card)
            .map_or(1, |card| card.card.rows_within(width, cx).max(1))
    }

    /// The width of the cards: the rows', past the line numbers, up to the transcript's cards.
    fn card_width(&self) -> Pixels {
        card_width(self.viewport_width() - px(GUTTER_WIDTH.mul_add(2., 24.)))
    }

    /// Lays the cards out again when the rows' width changed since they were.
    pub(super) fn follow_width(&mut self, cx: &mut Context<Self>) {
        let width = self.viewport_width();
        if (width - self.comments.width).abs() > px(1.) {
            self.comments.width = width;
            if !self.comments.cards.is_empty() {
                self.comments.laid_out.clear();
                let tab = cx.entity().downgrade();
                cx.defer(move |cx| {
                    tab.update(cx, Self::sync_comments).ok();
                });
            }
        }
    }

    /// The rows of the selection: from where it started to the cursor, in the cursor's file; the
    /// cursor's row without one.
    pub fn selected_rows(&self) -> std::ops::Range<usize> {
        let cursor = self.cursor;
        let anchor = self.comments.anchor.unwrap_or(cursor);
        anchor.min(cursor)..anchor.max(cursor) + 1
    }

    /// ⇧↓ and ⇧↑: the selection grows or shrinks from the cursor, over the cursor's file.
    pub fn select_by(&mut self, forward: bool, cx: &mut Context<Self>) {
        if self.comments.anchor.is_none() {
            self.comments.anchor = Some(self.cursor);
        }
        let file = self.rows.get(self.cursor).and_then(DiffRow::file);
        let mut row = self.cursor;
        loop {
            row = if forward {
                row + 1
            } else if let Some(row) = row.checked_sub(1) {
                row
            } else {
                return;
            };
            match self.rows.get(row) {
                Some(DiffRow::Comment { .. }) => {}
                Some(found) if found.file() == file && file.is_some() => break,
                _ => return,
            }
        }
        self.move_cursor_keeping_selection(row, cx);
    }

    /// The lines of the selection, in the cursor's file: the file's index and the lines' places.
    fn selected_lines(&self) -> Option<(usize, Vec<usize>)> {
        let file = self.rows.get(self.cursor).and_then(DiffRow::file)?;
        let lines: Vec<usize> = self
            .rows
            .get(self.selected_rows())?
            .iter()
            .filter_map(|row| match row {
                DiffRow::Line { file: of, line } if *of == file => Some(*line),
                _ => None,
            })
            .collect();
        (!lines.is_empty()).then_some((file, lines))
    }

    /// ⌥⌘M: a comment on the selected lines, or on the cursor's line. The comments show.
    pub fn add_comment(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.comments.view.as_ref().and_then(WeakEntity::upgrade) else {
            return;
        };
        let Some((file, lines)) = self.selected_lines() else {
            return;
        };
        let base = self
            .changes
            .read(cx)
            .base()
            .seen_key(self.files[file].checkout);
        let (excerpt, quote) = excerpt(&self.files[file], &lines, base);
        self.comments.anchor = None;
        if !self.comments_shown {
            self.comments_shown = true;
            self.layout_keeping_cursor(cx);
        }
        view.update(cx, |view, cx| {
            view.comment_on_file(excerpt, quote, "", window, cx);
        });
    }

    /// The keys of the comments: ⇧↓ and ⇧↑ select, ⌥⌘M comments and ⌘⌥V shows or hides them.
    pub(super) fn with_comment_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &editor::actions::SelectDown, _, cx| {
                this.select_by(true, cx);
            }))
            .on_action(cx.listener(|this, _: &editor::actions::SelectUp, _, cx| {
                this.select_by(false, cx);
            }))
            .on_action(cx.listener(|this, _: &crate::AddComment, window, cx| {
                this.add_comment(window, cx);
            }))
            .on_action(
                cx.listener(|this, _: &crate::ToggleCommentVisibility, window, cx| {
                    // Hiding the card being written hands the focus to the diff.
                    if this.comments_shown && this.in_comment(window, cx) {
                        window.focus(&this.focus, cx);
                    }
                    this.toggle_comments(cx);
                }),
            )
    }

    /// Whether the focus is in a comment's card, where the keys are the comment's.
    pub(super) fn in_comment(&self, window: &Window, cx: &App) -> bool {
        self.comments.cards.iter().any(|card| {
            card.card
                .editor()
                .is_some_and(|editor| editor.focus_handle(cx).contains_focused(window, cx))
        })
    }

    /// A row of a comment's card: the card on its first row, over the rows below it.
    pub(super) fn render_comment_row(
        &self,
        card: usize,
        part: u32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(found) = self.comments.cards.get(card).filter(|_| part == 0) else {
            return div().into_any_element();
        };
        let rows = self.card_rows(card, cx);
        div()
            .debug_selector({
                let id = found.card.id().to_owned();
                move || format!("diff-comment-{id}")
            })
            .h(px(
                ROW_HEIGHT * f32::from(u16::try_from(rows).unwrap_or(u16::MAX))
            ))
            .w_full()
            .child(render_card(
                &found.card,
                px(GUTTER_WIDTH * 2.),
                px(ROW_HEIGHT),
                self.card_width(),
                cx,
            ))
            .into_any_element()
    }
}

impl DiffTab {
    /// The width the rows show, without the scroll.
    fn viewport_width(&self) -> Pixels {
        let width = self.scroll.0.borrow().base_handle.bounds().size.width;
        if width > px(0.) { width } else { px(600.) }
    }
}

/// The line's number on its side, from one, and its diff prefix.
fn number_and_prefix(line: &Line) -> (u32, Option<char>) {
    let (number, prefix) = match line.kind {
        LineKind::Deleted => (line.old, '-'),
        LineKind::Added => (line.new, '+'),
        LineKind::Context => (line.new, ' '),
    };
    let number = number.map_or(0, |at| u32::try_from(at + 1).unwrap_or(u32::MAX));
    (number, Some(prefix))
}

/// The excerpt of the file's diff at the lines, by their places, with the lines around them; and
/// the selected text.
fn excerpt(file: &DiffFile, selected: &[usize], base: String) -> (FileExcerpt, String) {
    let first = selected.first().copied().unwrap_or_default();
    let last = selected.last().copied().unwrap_or_default();
    let from = first.saturating_sub(CONTEXT_LINES);
    let to = (last + CONTEXT_LINES).min(file.lines.len().saturating_sub(1));
    let text = |at: usize| {
        file.text(&file.lines[at])
            .trim_end_matches(['\n', '\r'])
            .to_owned()
    };
    let lines: Vec<ExcerptLine> = (from..=to)
        .map(|at| {
            let (number, prefix) = number_and_prefix(&file.lines[at]);
            ExcerptLine {
                number,
                prefix,
                text: text(at),
                selected: selected.binary_search(&at).is_ok(),
                model_selection: None,
            }
        })
        .collect();
    let quote = selected
        .iter()
        .map(|&at| text(at))
        .collect::<Vec<_>>()
        .join("\n");
    let start = number_and_prefix(&file.lines[first]).0;
    let end = number_and_prefix(&file.lines[last]).0;
    let end_column = u32::try_from(text(last).len() + 1).unwrap_or(u32::MAX);
    let excerpt = FileExcerpt {
        root: file.root.to_string_lossy().into_owned(),
        path: file.diff.path.to_string_lossy().into_owned(),
        diff: Some(base),
        start: TextPoint::new(start, 1),
        end: TextPoint::new(end, end_column),
        lines,
    };
    (excerpt, quote)
}
