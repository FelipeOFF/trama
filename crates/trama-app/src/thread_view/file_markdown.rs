//! The Markdown of a file tab rendered while the person edits it (#202), as the composer renders
//! the draft: the line under the caret shows its markers, every other line its rendered form.
//! The file has no transcript around it, so the images, the attachments and the drawings stay as
//! their source; a formula or a diagram shows as a code block.

use std::ops::Range;

use editor::{Editor, display_map::CustomBlockId};
use gpui::Entity;
use theme::ActiveTheme as _;
use ui::prelude::*;

use crate::highlight;
use crate::markdown::{Preview, caret_line, preview};

use super::blocks::{BlockKind, MarkdownPass, apply_preview};

/// The rendered Markdown of an editor: what the last pass ran on and the blocks it drew.
#[derive(Default)]
pub struct LiveMarkdown {
    pass: MarkdownPass,
    blocks: Vec<CustomBlockId>,
}

impl std::fmt::Debug for LiveMarkdown {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveMarkdown")
            .field("blocks", &self.blocks.len())
            .finish_non_exhaustive()
    }
}

impl LiveMarkdown {
    /// Renders the editor's Markdown around its caret, when the text or the caret's line changed.
    pub fn render(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        let (text, caret, selected) = {
            let editor = editor.read(cx);
            let snapshot = editor.buffer().read(cx).snapshot(cx);
            let selections = &editor.selections;
            let selection = *selections.newest_anchor();
            let caret = editor::ToOffset::to_offset(&selection.head(), &snapshot).0;
            let tail = editor::ToOffset::to_offset(&selection.tail(), &snapshot).0;
            (
                snapshot.text(),
                caret,
                selections.count() != 1 || tail != caret,
            )
        };
        let line = caret_line(&text, caret);
        if self.pass.is_current(&text, line, selected) {
            return;
        }
        let plan = preview(&text, caret);
        let blocks = blocks(&text, &plan, cx);
        self.apply(editor, &plan, blocks, window, cx);
        self.pass.record(text, line, selected);
    }

    /// Takes the rendering away: the editor shows the source.
    pub fn clear(&mut self, editor: &Entity<Editor>, window: &mut Window, cx: &mut App) {
        self.apply(editor, &Preview::default(), Vec::new(), window, cx);
        self.pass.invalidate();
    }

    fn apply(
        &mut self,
        editor: &Entity<Editor>,
        plan: &Preview,
        blocks: Vec<(Range<usize>, BlockKind)>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let old = std::mem::take(&mut self.blocks);
        self.blocks = editor.update(cx, |editor, cx| {
            apply_preview(editor, plan, &[], old, blocks, window, cx).0
        });
    }
}

/// The lines the plan swaps for blocks: the headings, the code blocks and the tables.
fn blocks(text: &str, plan: &Preview, cx: &App) -> Vec<(Range<usize>, BlockKind)> {
    let syntax = cx.theme().syntax().clone();
    let mut blocks = Vec::new();
    for heading in &plan.headings {
        let title = SharedString::from(text[heading.text.clone()].to_owned());
        blocks.push((
            heading.line.clone(),
            BlockKind::Heading(title, heading.level),
        ));
    }
    let mut occurrence = 0;
    let mut code = |lines: Range<usize>, source: String, highlights| {
        blocks.push((
            lines,
            BlockKind::Code {
                code: source,
                highlights,
                occurrence,
            },
        ));
        occurrence += 1;
    };
    for block in &plan.code_blocks {
        let source = text[block.code.clone()].to_owned();
        let highlights = highlight::highlights(&source, &block.language, &syntax);
        code(block.lines.clone(), source, highlights);
    }
    for formula in &plan.formulas {
        code(
            formula.lines.clone(),
            text[formula.formula.clone()].to_owned(),
            Vec::new(),
        );
    }
    for table in &plan.tables {
        blocks.push((table.lines.clone(), BlockKind::Table(table.rows.clone())));
    }
    blocks
}

/// The text style of rendered Markdown, as the composer's: the prose font, wrapped.
pub fn prose_style() -> gpui::TextStyleRefinement {
    gpui::TextStyleRefinement {
        font_family: Some(super::PROSE_FONT.into()),
        font_size: Some(px(super::PROSE_FONT_SIZE).into()),
        line_height: Some(relative(1.4)),
        color: Some(crate::style::color(crate::style::TEXT)),
        ..gpui::TextStyleRefinement::default()
    }
}
