//! The parts of the document: the transcript, an edited earlier prompt, the transcript after it
//! and the draft, joined in one multibuffer, and the editor that shows them.

use editor::{Editor, EditorMode, MultiBuffer, PathKey, SizingBehavior};
use gpui::{Entity, TextStyleRefinement};
use language::{Buffer, Capability, Point, language_settings::SoftWrap};
use ui::prelude::*;

use super::drawings::DiagramKeyContext;
use super::{PROSE_FONT, PROSE_FONT_SIZE, ThreadView};
use crate::style::{self, color};

/// The excerpts of the document, in order: the transcript (before an edited prompt), the edited
/// prompt, the transcript after it and the draft.
const HISTORY: u64 = 0;
const EDITED: u64 = 1;
const TAIL: u64 = 2;
const DRAFT: u64 = 3;

/// The buffers of the document and the multibuffer that joins them.
pub(super) struct Parts {
    pub(super) multibuffer: Entity<MultiBuffer>,
    /// The transcript, or its part before an edited prompt.
    pub(super) history: Entity<Buffer>,
    /// The earlier prompt the person edits, and the transcript after it.
    pub(super) edited: Entity<Buffer>,
    pub(super) tail: Entity<Buffer>,
    pub(super) draft: Entity<Buffer>,
}

impl Parts {
    /// Empty parts; the draft of a subagent's thread is read-only, as no one writes there (#169).
    pub(super) fn new(read_only_draft: bool, cx: &mut App) -> Self {
        let read_only = |cx: &mut App| {
            cx.new(|cx| {
                let mut buffer = Buffer::local("", cx);
                buffer.set_capability(Capability::ReadOnly, cx);
                buffer
            })
        };
        let history = read_only(cx);
        let tail = read_only(cx);
        let edited = cx.new(|cx| Buffer::local("", cx));
        let draft = if read_only_draft {
            read_only(cx)
        } else {
            cx.new(|cx| Buffer::local("", cx))
        };
        let multibuffer = cx.new(|_| MultiBuffer::without_headers(Capability::ReadWrite));
        Self {
            multibuffer,
            history,
            edited,
            tail,
            draft,
        }
    }

    /// The editor of the document, whose parts join with no boundary between them, as one
    /// document.
    pub(super) fn editor(&self, window: &mut Window, cx: &mut App) -> Entity<Editor> {
        let multibuffer = self.multibuffer.clone();
        let editor = cx.new(|cx| transcript_editor(multibuffer, window, cx));
        for buffer in [&self.history, &self.edited, &self.tail, &self.draft] {
            let id = buffer.read(cx).remote_id();
            editor.update(cx, |editor, cx| editor.disable_header_for_buffer(id, cx));
        }
        editor
    }

    /// The buffer that shows the transcript: the part after the edited prompt while the person
    /// edits one, or else the whole history.
    pub(super) const fn shown(&self, editing: bool) -> &Entity<Buffer> {
        if editing { &self.tail } else { &self.history }
    }

    /// The draft's text.
    pub(super) fn draft_text(&self, cx: &App) -> String {
        self.draft.read(cx).text()
    }

    /// The draft's length, in bytes.
    pub(super) fn draft_len(&self, cx: &App) -> usize {
        self.draft.read(cx).len()
    }

    /// Shows the parts that have something, and the edited prompt and the rest of the transcript
    /// after it while the person edits one.
    pub(super) fn set_excerpts(&self, editing: bool, cx: &mut App) {
        let mut buffers = Vec::new();
        let mut removed = Vec::new();
        let mut part = |order: u64, buffer: &Entity<Buffer>, shown: bool| {
            if shown {
                buffers.push((order, buffer.clone()));
            } else {
                removed.push(PathKey::sorted(order));
            }
        };
        // A thread without messages holds only the draft, so the caret has nowhere else to go.
        part(
            HISTORY,
            &self.history,
            !self.history.read(cx).text().is_empty(),
        );
        part(EDITED, &self.edited, editing);
        part(
            TAIL,
            &self.tail,
            editing && !self.tail.read(cx).text().is_empty(),
        );
        part(DRAFT, &self.draft, true);
        self.multibuffer.update(cx, |multibuffer, cx| {
            multibuffer.remove_excerpts_for_paths(removed, cx);
            for (order, buffer) in buffers {
                let end = buffer.read(cx).max_point();
                multibuffer.set_excerpts_for_path(
                    PathKey::sorted(order),
                    buffer,
                    [Point::zero()..end],
                    0,
                    cx,
                );
            }
        });
    }
}

impl ThreadView {
    pub(super) fn set_excerpts(&self, cx: &mut Context<Self>) {
        self.parts.set_excerpts(self.editing.is_some(), cx);
    }
}

fn transcript_editor(
    multibuffer: Entity<MultiBuffer>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> Editor {
    let mode = EditorMode::Full {
        scale_ui_elements_with_buffer_font_size: false,
        show_active_line_background: false,
        sizing_behavior: SizingBehavior::Default,
    };
    let mut editor = Editor::new(mode, multibuffer, None, window, cx);
    editor.register_addon(DiagramKeyContext::default());
    // Vim takes the composer when Vim mode is on (#154), as in Zed's agent composer.
    editor.set_use_modal_editing(true);
    // The gutter is the column of the avatars, as the reference's: the text of every message
    // starts right of it, and only the avatars are drawn in it.
    editor.set_show_gutter(true, cx);
    editor.set_show_line_numbers(false, cx);
    editor.set_show_git_diff_gutter(false, cx);
    editor.set_show_code_actions(false, cx);
    editor.set_show_runnables(false, cx);
    editor.set_show_breakpoints(false, cx);
    editor.set_show_bookmarks(false, cx);
    editor.set_show_indent_guides(false, cx);
    editor.set_show_wrap_guides(false, cx);
    editor.set_show_vertical_scrollbar(false, cx);
    editor.disable_expand_excerpt_buttons(cx);
    editor.set_soft_wrap_mode(SoftWrap::EditorWidth, cx);
    editor.set_text_style_refinement(TextStyleRefinement {
        font_family: Some(PROSE_FONT.into()),
        font_size: Some(px(PROSE_FONT_SIZE).into()),
        line_height: Some(relative(1.4)),
        color: Some(color(style::TEXT)),
        ..TextStyleRefinement::default()
    });
    editor
}
