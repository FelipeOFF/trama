//! ⌘A in the transcript (#166), as the reference's `thread_select_all_target`: it selects the
//! code of the fenced block around the selection, then the person's message around the caret (the
//! draft is one), and then the whole thread. A step whose range is already selected gives way to
//! the next, so ⌘A again widens the selection.

use std::ops::Range;

use editor::{MultiBufferOffset, SelectionEffects, ToOffset as _, actions::SelectAll};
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
        let text = snapshot.text();
        let caret = editor
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let selection = self.selected_range(cx);
        let draft = text.len() - self.draft.read(cx).len()..text.len();
        let document = self.shown(cx);
        let code = code_block_around(
            &text,
            markdown_sections(&document, draft.clone()),
            &selection,
        );
        if let Some(code) = code.filter(|code| *code != selection) {
            return code;
        }
        document
            .person
            .iter()
            .cloned()
            .chain(std::iter::once(draft))
            .find(|message| message.start <= caret && caret <= message.end)
            .filter(|message| *message != selection)
            .unwrap_or(0..text.len())
    }
}
