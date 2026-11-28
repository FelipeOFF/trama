//! ⌘A in the transcript (#166), as the reference's `thread_select_all_target`: it selects the
//! code of the fenced block around the selection, then the message around the caret (the draft is
//! one), and then the whole thread. A step whose range is already selected gives way to
//! the next, so ⌘A again widens the selection.

use std::ops::Range;

use editor::{MultiBufferOffset, SelectionEffects, ToOffset as _, actions::SelectAll};
use gpui::Focusable as _;
use ui::prelude::*;

use super::{ThreadView, markdown_sections};
use crate::markdown::code_block_around;

impl ThreadView {
    pub(super) fn select_all(
        &mut self,
        _: &SelectAll,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.editor.focus_handle(cx).is_focused(window) {
            return;
        }
        // The editor's own ⌘A would select the whole document.
        cx.stop_propagation();
        let target = self.select_all_target(cx);
        let range = MultiBufferOffset(target.start)..MultiBufferOffset(target.end);
        self.editor.update(cx, |editor, cx| {
            editor.change_selections(SelectionEffects::default(), window, cx, |selections| {
                selections.select_ranges([range]);
            });
        });
    }

    fn select_all_target(&self, cx: &App) -> Range<usize> {
        let editor = self.editor.read(cx);
        let snapshot = editor.buffer().read(cx).snapshot(cx);
        let entire = 0..snapshot.len().0;
        let caret = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let selection = self.selected_range(cx);
        if selection == entire {
            return entire;
        }
        let draft = entire.end - self.draft.read(cx).len()..entire.end;
        let document = self.shown(cx);
        let sections = markdown_sections(&document, draft.clone());
        let code = code_block_around(&snapshot.text(), sections.iter().cloned(), &selection);
        if let Some(code) = code.filter(|code| *code != selection) {
            return code;
        }
        let contains_caret = |range: &Range<usize>| range.start <= caret && caret <= range.end;
        let message = if contains_caret(&draft) {
            Some(draft)
        } else {
            document
                .person
                .iter()
                .find(|range| contains_caret(range))
                .cloned()
                .or_else(|| document.message_content_at(caret))
                .or_else(|| sections.into_iter().find(contains_caret))
        };
        message
            .filter(|range| {
                range.start <= selection.start && selection.end <= range.end && *range != selection
            })
            .unwrap_or(entire)
    }
}
