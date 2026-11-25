//! The end of a thread with the composer in use (image 8), on Zed's `editor` (#135, L24).
//!
//! One document holds the old messages (read-only) and the draft (editable), and the markdown
//! is rendered as the person types.

use std::{any::TypeId, ops::Range, sync::Arc};

use editor::{
    Editor, EditorEvent, EditorMode, FoldPlaceholder, HighlightKey, MultiBuffer, MultiBufferOffset,
    PathKey, SizingBehavior, ToOffset as _,
    actions::MoveToEnd,
    display_map::{
        BlockContext, BlockPlacement, BlockProperties, BlockStyle, Crease, CustomBlockId,
    },
};
use gpui::{
    Entity, Focusable as _, FontStyle, FontWeight, HighlightStyle, Image, ImageFormat,
    Subscription, TextStyleRefinement, WeakEntity, img,
};
use language::{Buffer, Capability, Point, language_settings::SoftWrap};
use ui::prelude::*;

use crate::{
    fixture,
    markdown::{Preview, preview},
    style::{self, color},
};

/// Rows of the transcript taken by the avatar above the draft.
const AVATAR_ROWS: u32 = 2;
/// Rows taken by a rendered heading, so its larger text fits.
const HEADING_ROWS: u32 = 2;
/// Width of the pasted image in the draft.
const IMAGE_WIDTH: f32 = 560.0;
/// Rows below the "image ⌄" label taken by the expanded image (at the 21 px prose line).
const IMAGE_ROWS: u32 = 18;
const PROSE_FONT: &str = ".ZedSans";
const PROSE_FONT_SIZE: f32 = 15.0;

/// Tags the folds that hide markdown markers, so a new pass removes only them.
struct MarkdownFold;

/// The highlight keys of the rendered markdown. The editor's key enum is closed, so the spike
/// borrows its indexed variant for styled spans.
const STRONG: HighlightKey = HighlightKey::ConsoleAnsiHighlight(0);
const EMPHASIS: HighlightKey = HighlightKey::ConsoleAnsiHighlight(1);
const CODE: HighlightKey = HighlightKey::ConsoleAnsiHighlight(2);
const RAW_HEADING: HighlightKey = HighlightKey::ConsoleAnsiHighlight(3);

pub struct ThreadView {
    editor: Entity<Editor>,
    draft: Entity<Buffer>,
    image: Arc<Image>,
    image_collapsed: bool,
    blocks: Vec<CustomBlockId>,
    /// The text and caret line of the last markdown pass, so a pass runs only on a change.
    rendered: Option<(String, usize)>,
    _subscription: Subscription,
}

impl std::fmt::Debug for ThreadView {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ThreadView")
            .field("image_collapsed", &self.image_collapsed)
            .field("blocks", &self.blocks)
            .finish_non_exhaustive()
    }
}

impl ThreadView {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let history = cx.new(|cx| {
            let mut buffer = Buffer::local(fixture::HISTORY, cx);
            buffer.set_capability(Capability::ReadOnly, cx);
            buffer
        });
        let draft = cx.new(|cx| Buffer::local(fixture::DRAFT, cx));
        let multibuffer = cx.new(|cx| {
            let mut multibuffer = MultiBuffer::without_headers(Capability::ReadWrite);
            for (order, buffer) in [(0, &history), (1, &draft)] {
                let end = buffer.read(cx).max_point();
                multibuffer.set_excerpts_for_path(
                    PathKey::sorted(order),
                    buffer.clone(),
                    [Point::zero()..end],
                    0,
                    cx,
                );
            }
            multibuffer
        });
        let editor = cx.new(|cx| transcript_editor(multibuffer, window, cx));
        let subscription = cx.subscribe_in(&editor, window, Self::on_editor_event);
        editor.update(cx, |editor, cx| editor.move_to_end(&MoveToEnd, window, cx));
        window.focus(&editor.focus_handle(cx), cx);
        let mut this = Self {
            editor,
            draft,
            image: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                fixture::PASTED_IMAGE.to_vec(),
            )),
            image_collapsed: false,
            blocks: Vec::new(),
            rendered: None,
            _subscription: subscription,
        };
        this.render_markdown(window, cx);
        this
    }

    /// The draft at the end of the transcript.
    pub fn draft_text(&self, cx: &App) -> String {
        self.draft.read(cx).text()
    }

    /// The whole transcript: the old messages and the draft, as one document.
    pub fn transcript_text(&self, cx: &App) -> String {
        self.editor.read(cx).text(cx)
    }

    /// The send button is enabled when the draft has content.
    pub fn can_send(&self, cx: &App) -> bool {
        !self.draft_text(cx).trim().is_empty()
    }

    pub const fn image_collapsed(&self) -> bool {
        self.image_collapsed
    }

    /// Folds or unfolds the pasted image under its "image ⌄" label.
    pub fn toggle_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.image_collapsed = !self.image_collapsed;
        self.rendered = None;
        self.render_markdown(window, cx);
        cx.notify();
    }

    fn on_editor_event(
        &mut self,
        _: &Entity<Editor>,
        event: &EditorEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            event,
            EditorEvent::Edited { .. } | EditorEvent::SelectionsChanged { .. }
        ) {
            self.render_markdown(window, cx);
            cx.notify();
        }
    }

    /// Restyles the transcript from its markdown. The line under the caret shows its markers,
    /// so the person edits the source; every other line shows the rendered form.
    fn render_markdown(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let snapshot = self.editor.read(cx).buffer().read(cx).snapshot(cx);
        let text = snapshot.text();
        let caret = self
            .editor
            .read(cx)
            .selections
            .newest_anchor()
            .head()
            .to_offset(&snapshot)
            .0;
        let plan = preview(&text, caret);
        if self
            .rendered
            .as_ref()
            .is_some_and(|(last, line)| *last == text && *line == plan.caret_line)
        {
            return;
        }
        let draft_start = text.len() - self.draft.read(cx).len();
        let blocks = self.blocks(&text, &plan, draft_start, cx);
        let old_blocks = std::mem::take(&mut self.blocks);
        self.blocks = self.editor.update(cx, |editor, cx| {
            apply_preview(editor, &plan, old_blocks, blocks, window, cx)
        });
        self.rendered = Some((text, plan.caret_line));
    }

    fn blocks(
        &self,
        text: &str,
        plan: &Preview,
        draft_start: usize,
        cx: &Context<Self>,
    ) -> Vec<(Range<usize>, Option<BlockKind>)> {
        let mut blocks = vec![(draft_start..draft_start, None)];
        for heading in &plan.headings {
            let title = SharedString::from(text[heading.text.clone()].to_string());
            blocks.push((
                heading.line.clone(),
                Some(BlockKind::Heading(title, heading.level)),
            ));
        }
        for line in &plan.images {
            blocks.push((
                line.clone(),
                Some(BlockKind::Image {
                    image: self.image.clone(),
                    collapsed: self.image_collapsed,
                    view: cx.entity().downgrade(),
                }),
            ));
        }
        blocks
    }
}

enum BlockKind {
    Heading(SharedString, u8),
    Image {
        image: Arc<Image>,
        collapsed: bool,
        view: WeakEntity<ThreadView>,
    },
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
    editor.set_show_gutter(false, cx);
    editor.set_show_line_numbers(false, cx);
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

fn apply_preview(
    editor: &mut Editor,
    plan: &Preview,
    old_blocks: Vec<CustomBlockId>,
    blocks: Vec<(Range<usize>, Option<BlockKind>)>,
    window: &mut Window,
    cx: &mut Context<Editor>,
) -> Vec<CustomBlockId> {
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
        (STRONG, &plan.strong, bold()),
        (EMPHASIS, &plan.emphasis, italic()),
        (CODE, &plan.code, code()),
        (RAW_HEADING, &plan.raw_headings, bold()),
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
    let properties = blocks
        .into_iter()
        .map(|(range, kind)| block_properties(anchors(&range), kind))
        .collect::<Vec<_>>();
    editor.insert_blocks(properties, None, cx)
}

fn block_properties(
    range: Range<editor::Anchor>,
    kind: Option<BlockKind>,
) -> BlockProperties<editor::Anchor> {
    let (placement, height, render): (_, _, editor::display_map::RenderBlock) = match kind {
        None => (
            BlockPlacement::Above(range.start),
            AVATAR_ROWS,
            Arc::new(render_avatar),
        ),
        Some(BlockKind::Heading(title, level)) => (
            BlockPlacement::Replace(range.start..=range.end),
            HEADING_ROWS,
            Arc::new(move |cx: &mut BlockContext| render_heading(&title, level, cx)),
        ),
        Some(BlockKind::Image {
            image,
            collapsed,
            view,
        }) => (
            BlockPlacement::Replace(range.start..=range.end),
            if collapsed { 1 } else { 1 + IMAGE_ROWS },
            Arc::new(move |cx: &mut BlockContext| render_image(&image, collapsed, &view, cx)),
        ),
    };
    BlockProperties {
        placement,
        height: Some(height),
        style: BlockStyle::Fixed,
        render,
        priority: 0,
    }
}

fn render_avatar(cx: &mut BlockContext) -> AnyElement {
    div()
        .pl(cx.margins.gutter.full_width())
        .pt_1()
        .child(
            div()
                .size(px(24.))
                .rounded_full()
                .bg(color(style::ELEMENT_BACKGROUND))
                .border_1()
                .border_color(color(style::BORDER))
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(10.))
                .text_color(color(style::TEXT_MUTED))
                .child(fixture::USER_INITIALS),
        )
        .into_any_element()
}

fn render_heading(title: &SharedString, level: u8, cx: &mut BlockContext) -> AnyElement {
    let size = match level {
        1 => 24.0,
        2 => 20.0,
        _ => 17.0,
    };
    div()
        .debug_selector(|| "heading".into())
        .pl(cx.margins.gutter.full_width())
        .h_full()
        .flex()
        .items_center()
        .font_family(PROSE_FONT)
        .text_size(px(size))
        .font_weight(FontWeight::BOLD)
        .text_color(color(style::TEXT))
        .child(title.clone())
        .into_any_element()
}

fn render_image(
    image: &Arc<Image>,
    collapsed: bool,
    view: &WeakEntity<ThreadView>,
    cx: &mut BlockContext,
) -> AnyElement {
    let (width, height) = fixture::PASTED_IMAGE_SIZE;
    let view = view.clone();
    v_flex()
        .pl(cx.margins.gutter.full_width())
        .child(
            h_flex()
                .id("image-toggle")
                .debug_selector(|| "image-toggle".into())
                .gap_1()
                .cursor_pointer()
                .child(Label::new("image").color(Color::Muted))
                .child(
                    Icon::new(if collapsed {
                        IconName::ChevronRight
                    } else {
                        IconName::ChevronDown
                    })
                    .size(IconSize::XSmall)
                    .color(Color::Muted),
                )
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| view.toggle_image(window, cx))
                        .ok();
                }),
        )
        .when(!collapsed, |this| {
            this.child(
                img(image.clone())
                    .debug_selector(|| "pasted-image".into())
                    .mt_2()
                    .w(px(IMAGE_WIDTH))
                    .h(px(IMAGE_WIDTH * height / width))
                    .rounded_md(),
            )
        })
        .into_any_element()
}

fn hidden_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| gpui::Empty.into_any_element()),
        constrain_width: false,
        merge_adjacent: false,
        type_tag: Some(TypeId::of::<MarkdownFold>()),
        collapsed_text: None,
    }
}

fn bullet_placeholder() -> FoldPlaceholder {
    FoldPlaceholder {
        render: Arc::new(|_, _, _| {
            div()
                .w(px(18.))
                .text_color(color(style::TEXT_MUTED))
                .child("•")
                .into_any_element()
        }),
        ..hidden_placeholder()
    }
}

fn bold() -> HighlightStyle {
    HighlightStyle {
        font_weight: Some(FontWeight::BOLD),
        ..HighlightStyle::default()
    }
}

fn italic() -> HighlightStyle {
    HighlightStyle {
        font_style: Some(FontStyle::Italic),
        ..HighlightStyle::default()
    }
}

fn code() -> HighlightStyle {
    HighlightStyle {
        background_color: Some(color(style::CODE_BACKGROUND)),
        ..HighlightStyle::default()
    }
}

impl Render for ThreadView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .size_full()
            .bg(color(style::CONTENT_BACKGROUND))
            .text_color(color(style::TEXT))
            .font_family(PROSE_FONT)
            .child(title_bar())
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .pl(px(50.))
                    .pt_2()
                    .child(div().size_full().max_w(px(760.)).child(self.editor.clone())),
            )
            .child(composer_bar(self.can_send(cx)))
    }
}

fn title_bar() -> impl IntoElement {
    h_flex()
        .h(px(32.))
        .flex_none()
        .pl(px(84.))
        .bg(color(style::TITLE_BAR_BACKGROUND))
        .border_b_1()
        .border_color(color(style::BORDER))
        .child(
            Label::new(fixture::THREAD_TITLE)
                .size(LabelSize::Small)
                .color(Color::Muted),
        )
}

fn composer_bar(can_send: bool) -> impl IntoElement {
    let muted = |name| Icon::new(name).size(IconSize::Small).color(Color::Muted);
    let send_color = if can_send {
        style::SEND_ENABLED
    } else {
        style::SEND_DISABLED
    };
    h_flex()
        .h(px(36.))
        .flex_none()
        .px_3()
        .justify_between()
        .border_t_1()
        .border_color(color(style::BORDER))
        .child(
            h_flex()
                .gap_1p5()
                .child(muted(IconName::Folder))
                .child(Label::new(fixture::PROJECT).size(LabelSize::Small))
                .child(Label::new("/").size(LabelSize::Small).color(Color::Muted))
                .child(
                    Label::new(fixture::BRANCH)
                        .size(LabelSize::Small)
                        .color(Color::Muted),
                )
                .child(div().pl_1().child(muted(IconName::FolderAdd))),
        )
        .child(
            h_flex()
                .gap_2p5()
                .child(muted(IconName::LoadCircle))
                .child(muted(IconName::Chat))
                .child(
                    h_flex()
                        .gap_1()
                        .child(muted(IconName::AiOpenAiCompat))
                        .child(Label::new(fixture::MODEL).size(LabelSize::Small)),
                )
                .child(
                    IconButton::new("send", IconName::Send)
                        .icon_size(IconSize::Small)
                        .icon_color(Color::Custom(color(send_color)))
                        .disabled(!can_send),
                ),
        )
}
