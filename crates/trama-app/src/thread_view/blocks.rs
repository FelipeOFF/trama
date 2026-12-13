//! The blocks the transcript's editor draws in place of lines or above them: the
//! transcript's cards, the rendered markdown, the drawings, the comments and the terminals.

use std::collections::{HashMap, HashSet};
use std::{any::TypeId, ops::Range, sync::Arc};

use editor::{
    Editor, MultiBufferOffset, MultiBufferSnapshot,
    display_map::{
        BlockContext, BlockPlacement, BlockProperties, BlockStyle, Crease, CustomBlockId,
    },
};
use gpui::{Entity, HighlightStyle, Image, WeakEntity};
use ui::prelude::*;

use crate::drawing::{self, DrawingKind};
use crate::highlight;
use crate::markdown::Preview;
use crate::request_form::RequestForm;
use crate::terminal::InlineTerminal;
use crate::transcript::{Block, Document};

use super::block_render::{
    avatar_circle, bold, bullet_placeholder, code, hidden_placeholder, italic, link, muted_style,
    render_attachment, render_code, render_heading, render_table, render_transcript_block,
};
use super::gutter_avatars::{AvatarKind, GutterAvatar, render_avatar_in_block};
use super::{
    AVATAR_GAP, AVATAR_SIZE, CODE, CommentCard, EMPHASIS, FOLDED_TERMINAL_BLOCK_ROWS, HEADING_ROWS,
    IMAGE_ROWS, LINK, MUTED, MarkdownFold, PendingStack, RAW_HEADING, STRONG, ShownDrawing,
    ShownImage, TERMINAL_BLOCK_ROWS, THUMBNAIL_ROWS, TerminalBlocks, ThreadView, image_source,
    render_comment_card, render_drawing, render_image, render_pending_stack, render_terminal,
};

/// The text, the caret line and whether text was selected at the last markdown pass.
#[derive(Default)]
pub(super) struct MarkdownPass(Option<(String, usize, bool)>);

impl MarkdownPass {
    /// Whether the last pass ran on this text, caret line and selection.
    pub(super) fn is_current(&self, text: &str, line: usize, selected: bool) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(last, last_line, was_selected)| {
                last == text && *last_line == line && *was_selected == selected
            })
    }

    /// Keeps what the pass ran on.
    pub(super) fn record(&mut self, text: String, line: usize, selected: bool) {
        self.0 = Some((text, line, selected));
    }

    /// Makes the next pass run, as after a change the text does not show.
    pub(super) fn invalidate(&mut self) {
        self.0 = None;
    }
}

pub(super) enum BlockKind {
    /// The person's avatar beside the draft.
    Avatar(WeakEntity<ThreadView>),
    /// The blank row between the messages and the draft.
    Gap,
    Heading(SharedString, u8),
    Image {
        image: Option<Arc<Image>>,
        folded: bool,
        /// A small preview in place of the image at the column's width.
        thumbnail: bool,
        source: SharedString,
        occurrence: usize,
        view: WeakEntity<ThreadView>,
    },
    /// A text the person attached, as a chip with its name and size.
    Attachment(SharedString),
    Code {
        code: String,
        highlights: Vec<(Range<usize>, HighlightStyle)>,
        /// Which code block of the document it is, for its selector.
        occurrence: usize,
    },
    Table(Vec<Vec<String>>),
    /// A drawn Mermaid diagram or formula (#148).
    Drawing(ShownDrawing),
    Transcript(Block, WeakEntity<ThreadView>, Option<Entity<RequestForm>>),
    /// The card of a comment (#177), under the line where its excerpt ends, or above a later
    /// line when the editor would drop it there.
    Comment(CommentCard, CardPlace),
    /// The stack of the comments not sent (#196), above the composer.
    PendingComments(PendingStack),
    /// An inline terminal of the thread (#146), with the person's avatar beside its header when
    /// it is the first one, in place of the draft (#174); a folded one shows its header alone.
    Terminal {
        terminal: Entity<InlineTerminal>,
        avatar: bool,
        folded: bool,
    },
}

impl BlockKind {
    fn replaces_row(&self, range: &Range<usize>) -> bool {
        !range.is_empty() && !matches!(self, Self::Comment(..) | Self::PendingComments(_))
    }

    const fn avatar(&self) -> Option<AvatarKind> {
        match self {
            Self::Avatar(_) => Some(AvatarKind::Composer),
            Self::Transcript(Block::Avatar, ..) => Some(AvatarKind::Person),
            Self::Transcript(Block::AgentAvatar, ..) => Some(AvatarKind::Agent),
            _ => None,
        }
    }
}

/// Extract avatars on text rows. An avatar beside a replacement stays in the block stack.
pub(super) fn take_gutter_avatars(
    blocks: &mut Vec<(Range<usize>, BlockKind)>,
    snapshot: &MultiBufferSnapshot,
) -> Arc<[GutterAvatar]> {
    let replacements: HashSet<_> = blocks
        .iter()
        .filter(|(range, kind)| kind.replaces_row(range))
        .map(|(range, _)| range.start)
        .collect();
    let mut avatars = Vec::new();
    blocks.retain(|(range, block)| {
        let Some(kind) = block
            .avatar()
            .filter(|_| !replacements.contains(&range.start))
        else {
            return true;
        };
        avatars.push(GutterAvatar {
            anchor: snapshot.anchor_after(MultiBufferOffset(range.start)),
            kind,
        });
        false
    });
    avatars.sort_unstable_by(|a, b| a.anchor.cmp(&b.anchor, snapshot));
    avatars.into()
}

/// Where a comment's card goes. The editor drops a block on a line whose start is folded, as the
/// hidden markers of `**bold**` or a list's bullet at the start of the line (#196): the card
/// then goes above the next line whose start is not folded, which shows it in the same place.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum CardPlace {
    Below,
    Above,
}

/// The card's range and place for an excerpt that ends at `end` in the text.
pub(super) fn card_place(
    text: &str,
    end: usize,
    folded: &[Range<usize>],
) -> (Range<usize>, CardPlace) {
    let is_folded = |at: usize| {
        folded
            .iter()
            .any(|range| range.start <= at && at < range.end)
    };
    let line_start = text[..end].rfind('\n').map_or(0, |at| at + 1);
    if !is_folded(line_start) {
        return (end..end, CardPlace::Below);
    }
    let mut at = end;
    while let Some(next) = text[at..].find('\n') {
        at += next + 1;
        if !is_folded(at) {
            return (at..at, CardPlace::Above);
        }
    }
    (end..end, CardPlace::Below)
}

pub(super) fn apply_preview(
    editor: &mut Editor,
    plan: &Preview,
    muted: &[Range<usize>],
    old_blocks: Vec<CustomBlockId>,
    blocks: Vec<(Range<usize>, BlockKind)>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> (Vec<CustomBlockId>, TerminalBlocks) {
    let snapshot = editor.buffer().read(cx).snapshot(cx);
    let anchors = |range: &Range<usize>| {
        snapshot.anchor_after(MultiBufferOffset(range.start))
            ..snapshot.anchor_before(MultiBufferOffset(range.end))
    };
    editor.remove_folds_with_type(
        &[MultiBufferOffset(0)..snapshot.len()],
        TypeId::of::<MarkdownFold>(),
        false,
        cx,
    );
    editor.remove_blocks(old_blocks.into_iter().collect(), None, cx);
    for (key, ranges, style) in [
        (STRONG, plan.strong.as_slice(), bold()),
        (EMPHASIS, plan.emphasis.as_slice(), italic()),
        (CODE, plan.code.as_slice(), code()),
        (RAW_HEADING, plan.raw_headings.as_slice(), bold()),
        (LINK, plan.links.as_slice(), link()),
        (MUTED, muted, muted_style()),
    ] {
        editor.clear_highlights(key, cx);
        if !ranges.is_empty() {
            editor.highlight_text(key, ranges.iter().map(&anchors).collect(), style, cx);
        }
    }
    let creases = plan
        .hidden
        .iter()
        .map(|range| (range, hidden_placeholder()))
        .chain(
            plan.bullets
                .iter()
                .map(|range| (range, bullet_placeholder())),
        )
        .map(|(range, placeholder)| {
            Crease::simple(
                MultiBufferOffset(range.start)..MultiBufferOffset(range.end),
                placeholder,
            )
        })
        .collect();
    editor.fold_creases(creases, false, window, cx);
    let (properties, terminals): (Vec<_>, Vec<_>) = layout_blocks(blocks, anchors, cx).unzip();
    let ids = editor.insert_blocks(properties, None, cx);
    let terminals = ids
        .iter()
        .copied()
        .zip(terminals)
        .flat_map(|(block, terminals)| {
            terminals
                .into_iter()
                .map(move |(id, row)| (id, (block, row)))
        })
        .collect();
    (ids, terminals)
}

pub(super) type AnchoredBlock = BlockProperties<editor::Anchor>;
pub(super) type TerminalId = trama_runtime::TerminalId;

pub(super) fn layout_blocks(
    blocks: Vec<(Range<usize>, BlockKind)>,
    anchors: impl Fn(&Range<usize>) -> Range<editor::Anchor>,
    cx: &App,
) -> impl Iterator<Item = (AnchoredBlock, Vec<(TerminalId, u32)>)> {
    let mut above: HashMap<_, Vec<_>> = HashMap::new();
    let mut layout = Vec::new();
    // The callers emit the blocks above each line before the one that replaces it.
    for (range, kind) in blocks {
        let terminal = match &kind {
            BlockKind::Terminal { terminal, .. } => Some(terminal.read(cx).id()),
            _ => None,
        };
        if let BlockKind::Comment(card, place) = kind {
            let anchor = anchors(&range).end;
            let block = comment_block(anchor, card, place, cx);
            match place {
                CardPlace::Below => layout.push((block, Vec::new())),
                CardPlace::Above => above.entry(range.start).or_default().push((block, None)),
            }
            continue;
        }
        if let BlockKind::PendingComments(stack) = kind {
            let block = pending_stack_block(anchors(&range).start, stack, cx);
            above.entry(range.start).or_default().push((block, None));
            continue;
        }
        let replaces_row = kind.replaces_row(&range);
        let block = block_properties(anchors(&range), kind);
        if !replaces_row {
            above
                .entry(range.start)
                .or_default()
                .push((block, terminal));
        } else if let Some(prefix) = above.remove(&range.start) {
            layout.push(stack_with_replacement(block, prefix));
        } else {
            layout.push((block, Vec::new()));
        }
    }
    layout.into_iter().chain(
        above
            .into_values()
            .flatten()
            .map(|(block, terminal)| (block, terminal.map(|id| (id, 0)).into_iter().collect())),
    )
}

/// The editor discards `Above` blocks on replaced rows. Draw them with the replacement instead.
pub(super) fn stack_with_replacement(
    mut body: AnchoredBlock,
    prefix: Vec<(AnchoredBlock, Option<TerminalId>)>,
) -> (AnchoredBlock, Vec<(TerminalId, u32)>) {
    let mut renderers = Vec::new();
    let mut terminals = Vec::new();
    let mut rows = 0;
    for (block, terminal) in prefix {
        let height = block.height.unwrap_or_default();
        if let Some(id) = terminal {
            terminals.push((id, rows));
        }
        renderers.push((height, block.render));
        rows += height;
    }
    let body_rows = body.height.unwrap_or_default();
    renderers.push((body_rows, body.render));
    body.height = Some(rows + body_rows);
    body.render = Arc::new(move |cx: &mut BlockContext| {
        v_flex()
            .w_full()
            .children(renderers.iter().map(|(height, render)| {
                let height = Pixels::from(f64::from(cx.line_height) * f64::from(*height));
                div().w_full().h(height).flex_none().child(render(cx))
            }))
            .into_any_element()
    });
    (body, terminals)
}

/// The card of a comment, under the line where its excerpt ends or above the line it goes on.
pub(super) fn comment_block(
    anchor: editor::Anchor,
    card: CommentCard,
    place: CardPlace,
    cx: &App,
) -> AnchoredBlock {
    BlockProperties {
        placement: match place {
            CardPlace::Below => BlockPlacement::Below(anchor),
            CardPlace::Above => BlockPlacement::Above(anchor),
        },
        height: Some(card.rows(cx)),
        style: BlockStyle::Fixed,
        render: Arc::new(move |cx: &mut BlockContext| render_comment_card(&card, cx)),
        priority: 0,
    }
}

/// The card of a comment on a file, under the line where its excerpt ends in a file tab (#208).
pub fn file_comment_block(
    anchor: editor::Anchor,
    card: CommentCard,
    width: Pixels,
    cx: &App,
) -> AnchoredBlock {
    BlockProperties {
        placement: BlockPlacement::Below(anchor),
        height: Some(card.rows_within(width, cx)),
        style: BlockStyle::Fixed,
        render: Arc::new(move |cx: &mut BlockContext| {
            let left = cx.margins.gutter.full_width();
            super::render_card(&card, left, cx.line_height, width, cx.app)
        }),
        priority: 0,
    }
}

/// The stack of the comments not sent, above the line where the draft starts.
pub(super) fn pending_stack_block(
    start: editor::Anchor,
    stack: PendingStack,
    cx: &App,
) -> AnchoredBlock {
    BlockProperties {
        placement: BlockPlacement::Above(start),
        height: Some(stack.rows(cx)),
        style: BlockStyle::Fixed,
        render: Arc::new(move |cx: &mut BlockContext| render_pending_stack(&stack, cx)),
        priority: 0,
    }
}

pub(super) fn block_properties(
    range: Range<editor::Anchor>,
    kind: BlockKind,
) -> BlockProperties<editor::Anchor> {
    let replace = BlockPlacement::Replace(range.start..=range.end);
    let (placement, height, render): (_, _, editor::display_map::RenderBlock) = match kind {
        BlockKind::Avatar(view) => (
            BlockPlacement::Above(range.start),
            Block::Avatar.rows(),
            Arc::new(move |cx: &mut BlockContext| {
                render_avatar_in_block(AvatarKind::Composer, &view, cx)
            }),
        ),
        BlockKind::Gap => (
            BlockPlacement::Above(range.start),
            1,
            Arc::new(|_: &mut BlockContext| div().into_any_element()),
        ),
        BlockKind::Heading(title, level) => (
            replace,
            HEADING_ROWS,
            Arc::new(move |cx: &mut BlockContext| render_heading(&title, level, cx)),
        ),
        BlockKind::Image {
            image,
            folded,
            thumbnail,
            source,
            occurrence,
            view,
        } => {
            let rows = image_rows(folded || image.is_none(), thumbnail);
            let shown = ShownImage {
                image,
                folded,
                rows,
                source,
                occurrence,
            };
            (
                replace,
                1 + u32::from(rows),
                Arc::new(move |cx: &mut BlockContext| render_image(&shown, &view, cx)),
            )
        }
        BlockKind::Attachment(label) => (
            replace,
            1,
            Arc::new(move |cx: &mut BlockContext| render_attachment(&label, cx)),
        ),
        BlockKind::Code {
            code,
            highlights,
            occurrence,
        } => (
            replace,
            u32::try_from(code.lines().count()).unwrap_or(0) + 1,
            Arc::new(move |cx: &mut BlockContext| render_code(&code, &highlights, occurrence, cx)),
        ),
        BlockKind::Table(rows) => (
            replace,
            u32::try_from(rows.len()).unwrap_or(0) + 1,
            Arc::new(move |cx: &mut BlockContext| render_table(&rows, cx)),
        ),
        BlockKind::Drawing(shown) => (
            replace,
            1, // The editor measures the drawing and rounds its height to whole rows.
            Arc::new(move |cx: &mut BlockContext| render_drawing(&shown, cx)),
        ),
        BlockKind::Terminal {
            terminal,
            avatar,
            folded,
        } => (
            BlockPlacement::Above(range.start),
            if folded {
                FOLDED_TERMINAL_BLOCK_ROWS
            } else {
                TERMINAL_BLOCK_ROWS
            },
            terminal_block(terminal, avatar),
        ),
        BlockKind::Comment(..) | BlockKind::PendingComments(_) => {
            unreachable!("a comment's card and the stack are laid out apart")
        }
        BlockKind::Transcript(block, view, form) => (
            if block.replaces() {
                replace
            } else {
                BlockPlacement::Above(range.start)
            },
            block.rows(),
            Arc::new(move |cx: &mut BlockContext| {
                render_transcript_block(&block, &view, form.as_ref(), cx)
            }),
        ),
    };
    BlockProperties {
        placement,
        // A block of no rows, as the avatar, draws over the line it sits above.
        height: (height > 0).then_some(height),
        style: BlockStyle::Fixed,
        render,
        priority: 0,
    }
}

/// Draws an inline terminal's block, with the person's avatar in the gutter when asked.
pub(super) fn terminal_block(
    terminal: Entity<InlineTerminal>,
    avatar: bool,
) -> editor::display_map::RenderBlock {
    Arc::new(move |cx: &mut BlockContext| {
        let avatar = avatar.then(|| {
            let left = (cx.margins.gutter.full_width() - AVATAR_SIZE - AVATAR_GAP).max(px(0.));
            avatar_circle("composer-avatar").left(left)
        });
        render_terminal(&terminal, avatar, cx)
    })
}

/// The rows of an image under its label: none when it is folded or not loaded yet.
pub(super) const fn image_rows(hidden: bool, thumbnail: bool) -> u8 {
    match (hidden, thumbnail) {
        (true, _) => 0,
        (false, true) => THUMBNAIL_ROWS,
        (false, false) => IMAGE_ROWS,
    }
}

impl ThreadView {
    /// The blocks above the draft: the inline terminals, the blank row under the messages and the
    /// person's avatar beside the draft's first line.
    pub(super) fn draft_blocks(
        &self,
        draft_start: usize,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, BlockKind)> {
        let draft = draft_start..draft_start;
        let mut blocks = Vec::new();
        // A blank row parts the draft from the messages above it, as a blank line parts them.
        if draft_start > 0 {
            blocks.push((draft.clone(), BlockKind::Gap));
        }
        // The comments not sent, in a stack right above the composer (#196).
        if let Some(stack) = self.pending_stack(cx) {
            blocks.push((draft.clone(), BlockKind::PendingComments(stack)));
        }
        // The composer of a subagent's thread is closed (#169): no one writes there.
        let avatar = self.store.read(cx).subagent_parent().is_none();
        // The inline terminals open where the draft is, as the reference's (#174): the first one
        // takes the person's avatar beside its header, and the draft follows them.
        let terminals = self.terminals().read(cx).inline(cx);
        if terminals.is_empty() && avatar {
            blocks.push((draft.clone(), BlockKind::Avatar(cx.weak_entity())));
        }
        blocks.extend(terminals.into_iter().enumerate().map(|(index, terminal)| {
            let folded = terminal.read(cx).folded();
            (
                draft.clone(),
                BlockKind::Terminal {
                    terminal,
                    avatar: avatar && index == 0,
                    folded,
                },
            )
        }));
        blocks
    }

    pub(super) fn blocks(
        &self,
        document: &Document,
        text: &str,
        plan: &Preview,
        draft_start: usize,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, BlockKind)> {
        let view = cx.entity().downgrade();
        let mut blocks = self.draft_blocks(draft_start, cx);
        for placed in &document.blocks {
            let form = match &placed.block {
                Block::Request(card) => self.request_forms.get(card.key).cloned(),
                _ => None,
            };
            blocks.push((
                placed.line.clone(),
                BlockKind::Transcript(placed.block.clone(), view.clone(), form),
            ));
        }
        let folded: Vec<Range<usize>> = plan.hidden.iter().chain(&plan.bullets).cloned().collect();
        for (range, card) in self.comment_cards(cx) {
            let (at, place) = card_place(text, range.end, &folded);
            blocks.push((at, BlockKind::Comment(card, place)));
        }
        for heading in &plan.headings {
            let title = SharedString::from(text[heading.text.clone()].to_string());
            blocks.push((
                heading.line.clone(),
                BlockKind::Heading(title, heading.level),
            ));
        }
        let thumbnail = self.images.thumbnails();
        let mut occurrences = HashMap::new();
        for line in &plan.images {
            let source = image_source(&text[line.clone()]);
            let occurrence = occurrences.entry(source).or_insert(0);
            blocks.push((
                line.clone(),
                BlockKind::Image {
                    image: self.images.get(source),
                    folded: self.images.folded(source, *occurrence),
                    thumbnail,
                    source: source.into(),
                    occurrence: *occurrence,
                    view: view.clone(),
                },
            ));
            *occurrence += 1;
        }
        for (line, label) in &plan.attachments {
            let label = SharedString::from(text[label.clone()].to_owned());
            blocks.push((line.clone(), BlockKind::Attachment(label)));
        }
        let syntax = cx.theme().syntax().clone();
        let mut drawn = HashMap::new();
        let mut diagram_occurrences = HashMap::new();
        let mut code_blocks = 0;
        let mut code = |code: String, highlights| {
            code_blocks += 1;
            BlockKind::Code {
                code,
                highlights,
                occurrence: code_blocks - 1,
            }
        };
        for block in &plan.code_blocks {
            let source = text[block.code.clone()].to_owned();
            let highlights = highlight::highlights(&source, &block.language, &syntax);
            let kind = if drawing::is_mermaid(&block.language) {
                let occurrence = diagram_occurrences
                    .entry(&text[block.code.clone()])
                    .or_insert(0);
                let kind = self.drawn_block(
                    DrawingKind::Mermaid,
                    &source,
                    &highlights,
                    &mut drawn,
                    *occurrence,
                    cx,
                );
                *occurrence += 1;
                kind
            } else {
                None
            };
            blocks.push((
                block.lines.clone(),
                kind.unwrap_or_else(|| code(source, highlights)),
            ));
        }
        for formula in &plan.formulas {
            let latex = text[formula.formula.clone()].to_owned();
            let kind = self.drawn_block(DrawingKind::Math, &latex, &[], &mut drawn, 0, cx);
            blocks.push((
                formula.lines.clone(),
                kind.unwrap_or_else(|| code(latex, Vec::new())),
            ));
        }
        for table in &plan.tables {
            blocks.push((table.lines.clone(), BlockKind::Table(table.rows.clone())));
        }
        blocks
    }
}

#[cfg(test)]
#[path = "blocks_tests.rs"]
mod tests;
