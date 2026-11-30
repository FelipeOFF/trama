//! Where the caret and the selection sit in the document, relative to the draft at its end.

use std::ops::Range;

use editor::actions::{Backtab, Tab};
use editor::{MultiBufferOffset, SelectionEffects, ToOffset as _};
use gpui::Focusable as _;
use ui::prelude::*;

use super::ThreadView;

impl ThreadView {
    /// Puts the caret at the offset of the transcript, as a click there does.
    pub fn move_caret_to(&mut self, offset: usize, window: &mut Window, cx: &mut Context<Self>) {
        let at = MultiBufferOffset(offset);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at..at]);
            });
        });
    }

    pub(super) fn selection_offsets(&self, cx: &App) -> Vec<Range<MultiBufferOffset>> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        editor
            .selections
            .disjoint_anchors()
            .iter()
            .map(|selection| {
                let (start, end) = (
                    selection.start.to_offset(&snapshot),
                    selection.end.to_offset(&snapshot),
                );
                start.min(end)..start.max(end)
            })
            .collect()
    }

    /// Whether the caret is at the start of a line of the draft, with nothing selected: where
    /// a `!` opens a shell, as the reference's `OpenInteractiveShellAtLineStart`.
    pub(super) fn caret_at_draft_line_start(&self, cx: &App) -> bool {
        let selections = self.selection_offsets(cx);
        let [selection] = selections.as_slice() else {
            return false;
        };
        if selection.start != selection.end {
            return false;
        }
        let Some(offset) = self.caret_in_draft(cx) else {
            return false;
        };
        let draft = self.draft_text(cx);
        draft
            .get(..offset)
            .is_some_and(|before| before.is_empty() || before.ends_with('\n'))
    }

    /// Where the caret sits in the draft, if it is there.
    pub(super) fn caret_in_draft(&self, cx: &App) -> Option<usize> {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        let caret = self
            .editor
            .read(cx)
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let draft_start = snapshot.len().0 - self.parts.draft_len(cx);
        caret.checked_sub(draft_start)
    }

    pub(super) fn caret_in_read_only_excerpt(&self, window: &Window, cx: &App) -> bool {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return false;
        }
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        snapshot
            .anchor_to_buffer_anchor(editor.selections.newest_anchor().head())
            .is_some_and(|(_, buffer)| !buffer.capability.editable())
    }

    pub(super) fn with_transcript_tab_navigation(element: Div, cx: &Context<Self>) -> Div {
        element
            .capture_action(cx.listener(|this, _: &Tab, window, cx| {
                if this.caret_in_read_only_excerpt(window, cx) {
                    cx.stop_propagation();
                    window.focus_next(cx);
                }
            }))
            .capture_action(cx.listener(|this, _: &Backtab, window, cx| {
                if this.caret_in_read_only_excerpt(window, cx) {
                    cx.stop_propagation();
                    window.focus_prev(cx);
                }
            }))
    }

    /// The selection's endpoints relative to the draft, in the order it was made.
    pub(super) fn selection_in_draft(&self, cx: &App) -> Option<Range<usize>> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let draft_start = snapshot.len().0 - self.parts.draft_len(cx);
        let selection = editor.selections.newest_anchor();
        let start = selection
            .tail()
            .to_offset(&snapshot)
            .0
            .checked_sub(draft_start)?;
        let end = selection
            .head()
            .to_offset(&snapshot)
            .0
            .checked_sub(draft_start)?;
        Some(start..end)
    }

    pub(super) fn put_caret_in_draft(
        &self,
        offset: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.select_in_draft(offset..offset, window, cx);
    }

    /// Restores the selection after the transcript above the draft changes.
    pub(super) fn select_in_draft(
        &self,
        range: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let draft = self.parts.draft_len(cx);
        self.editor.update(cx, |editor, cx| {
            let start = editor.buffer().read(cx).snapshot(cx).len().0 - draft;
            let at = |offset: usize| MultiBufferOffset(start + offset.min(draft));
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([at(range.start)..at(range.end)]);
            });
        });
    }
}
