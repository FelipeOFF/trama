//! The caret on the row of an avatar (#237).
//!
//! The avatar is a block of no rows laid out on the row of the line it stands beside, and the
//! editor draws no caret on a row a block lays out on. So the caret of the first line of the draft
//! (the whole of an empty thread's composer) and of each message of the person never showed. A
//! block of no rows at the caret draws it instead, at the x the editor gives the block's anchor,
//! which is where the editor would have drawn it.

use std::sync::Arc;

use editor::{
    Anchor, Editor,
    display_map::{
        BlockContext, BlockId, BlockPlacement, BlockProperties, BlockStyle, CustomBlockId,
        DisplayRow,
    },
};
use language::CursorShape;
use ui::prelude::*;

use super::ThreadView;

/// The caret comes after the other blocks above its line, the avatar's and the gap's (see
/// `BlockKind::priority`), so it draws on the line itself.
const AFTER_THE_AVATAR: usize = 2;
/// The width of the caret's bar, as the editor draws it.
const BAR_WIDTH: Pixels = px(2.);
/// The thickness of the underline caret, as the editor draws it.
const UNDERLINE_HEIGHT: Pixels = px(2.);
/// A block caret keeps the letter under it readable.
const BLOCK_OPACITY: f32 = 0.5;

/// The block that draws the caret, and where and how.
pub(super) struct CaretBlock {
    id: CustomBlockId,
    at: Anchor,
    shape: CursorShape,
}

impl ThreadView {
    /// Draws the caret of the editor in a block when its row is the row of an avatar, and takes
    /// the block away when it is not. The editor draws the caret of any other row itself.
    pub(super) fn sync_avatar_caret(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let editor = self.editor.clone();
        let shown = self.avatar_caret.take();
        let wanted = editor.update(cx, |editor, cx| {
            let own = shown.as_ref().map(|shown| BlockId::Custom(shown.id));
            caret_on_an_avatar_row(editor, own, window, cx)
        });
        self.avatar_caret = match (shown, wanted) {
            (Some(shown), Some((at, shape))) if shown.at == at && shown.shape == shape => {
                Some(shown)
            }
            (shown, wanted) => editor.update(cx, |editor, cx| {
                if let Some(shown) = shown {
                    editor.remove_blocks(std::iter::once(shown.id).collect(), None, cx);
                }
                wanted.and_then(|(at, shape)| {
                    let block = caret_block(at, shape);
                    let id = editor.insert_blocks([block], None, cx).pop()?;
                    Some(CaretBlock { id, at, shape })
                })
            }),
        };
    }
}

/// Where the caret is, if the editor would draw it and its row is the row of an avatar.
/// `own` is the caret's block from before, which does not count as an avatar.
fn caret_on_an_avatar_row(
    editor: &Editor,
    own: Option<BlockId>,
    window: &mut Window,
    cx: &mut App,
) -> Option<(Anchor, CursorShape)> {
    if !editor.show_local_cursors(window, cx) {
        return None;
    }
    let snapshot = editor.snapshot(window, cx);
    let row = editor
        .selections
        .newest_display(&snapshot.display_snapshot)
        .head()
        .row();
    let next = DisplayRow(row.0 + 1);
    let on_avatar = snapshot
        .blocks_in_range(row..next)
        .any(|(at, block)| at == row && !block.has_height() && Some(block.id()) != own);
    on_avatar.then(|| {
        (
            editor.selections.newest_anchor().head(),
            editor.cursor_shape(),
        )
    })
}

fn caret_block(at: Anchor, shape: CursorShape) -> BlockProperties<Anchor> {
    BlockProperties {
        placement: BlockPlacement::Above(at),
        height: None,
        style: BlockStyle::Fixed,
        render: Arc::new(move |cx: &mut BlockContext| render_caret(shape, cx)),
        priority: AFTER_THE_AVATAR,
    }
}

fn render_caret(shape: CursorShape, cx: &mut BlockContext) -> AnyElement {
    let player = cx.editor_style.local_player;
    let caret = div()
        .debug_selector(|| "composer-caret".to_owned())
        .absolute()
        .left(cx.anchor_x);
    let caret = match shape {
        CursorShape::Bar => caret.w(BAR_WIDTH).h(cx.line_height).bg(player.cursor),
        CursorShape::Block => caret
            .w(cx.em_width)
            .h(cx.line_height)
            .bg(player.cursor)
            .opacity(BLOCK_OPACITY),
        CursorShape::Hollow => caret
            .w(cx.em_width)
            .h(cx.line_height)
            .border_1()
            .border_color(player.cursor),
        CursorShape::Underline => caret
            .w(cx.em_width)
            .h(UNDERLINE_HEIGHT)
            .top(cx.line_height - UNDERLINE_HEIGHT)
            .bg(player.cursor),
    };
    div().relative().child(caret).into_any_element()
}
