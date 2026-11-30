//! The Mermaid diagrams and the formulas of the document (#148): the ones drawn or being drawn,
//! and the diagrams the person switched to their source. A diagram sits in a frame with its tabs
//! and controls, and the person zooms it, pans it and moves over its nodes with the keys (#176).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use editor::display_map::BlockContext;
use gpui::{
    Bounds, ClipboardItem, ElementId, HighlightStyle, KeyContext, MouseButton, Point, RenderImage,
    Size, StyledText, Task, WeakEntity, canvas, img, point, size,
};
use ui::{IconButton, TintColor, Tooltip, prelude::*};

use super::{BlockKind, CODE_FONT, CODE_FONT_SIZE, ThreadView};
use crate::drawing::{self, DrawingKey, DrawingKind, Drawn, PanZoom, ZOOM_IN, ZOOM_OUT};
use crate::markdown::Preview;
use crate::style::{self, color};
use crate::{ExitMermaidDiagram, FocusMermaidDiagram, NextMermaidNode, PreviousMermaidNode};

/// The key context of the transcript while the caret is on a drawn diagram, where ↩ moves to its
/// nodes, and while a node is focused, where ⇥ and ⇧⇥ move over them and ⎋ leaves (#176).
pub const DIAGRAM_CONTEXT: &str = "MermaidDiagram";
pub const NODE_CONTEXT: &str = "MermaidNode";

/// Mermaid shortcuts belong to the transcript editor, including when it hosts other editors.
#[derive(Default)]
pub(super) struct DiagramKeyContext(pub Option<&'static str>);

impl DiagramKeyContext {
    pub(super) fn update(self, editor: &mut editor::Editor) {
        if let Some(addon) = editor.addon_mut::<Self>() {
            *addon = self;
        }
    }
}

impl editor::Addon for DiagramKeyContext {
    fn extend_key_context(&self, context: &mut KeyContext, _: &App) {
        if let Some(diagram) = self.0 {
            context.add(diagram);
        }
    }

    fn to_any(&self) -> &dyn std::any::Any {
        self
    }

    fn to_any_mut(&mut self) -> Option<&mut dyn std::any::Any> {
        Some(self)
    }
}

/// The share of the window's height a diagram's frame takes, as the reference's.
const FRAME_SHARE: f32 = 0.7;
/// The space around a diagram in its frame, as the reference's.
const FRAME_PADDING: f32 = 9.;
const NODE_HORIZONTAL_PADDING: f32 = 16.;
/// What one pixel of ⌘-scroll multiplies the zoom by, past 1.
const SCROLL_ZOOM: f32 = 0.01;

/// The boxes of a diagram's nodes, as fractions of its image.
pub(super) type Nodes = Arc<[Bounds<f32>]>;

/// A diagram of the document: its source and which of the identical ones it is.
pub(super) type DiagramId = (String, usize);

/// The zoom, the pan and the focused node of one diagram (#176). A new view of the thread starts
/// them over.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct DiagramView {
    pan_zoom: PanZoom,
    node: Option<usize>,
    /// Where the drag that pans the diagram was last.
    drag: Option<Point<Pixels>>,
}

/// The view's drawings, by kind and source.
#[derive(Default)]
pub(super) struct Drawings {
    drawn: HashMap<DrawingKey, Drawn>,
    /// The occurrences of each diagram source the person switched to Source.
    sources: HashMap<String, HashSet<usize>>,
    views: HashMap<DiagramId, DiagramView>,
    /// The drawn diagram the caret is on, in the transcript above the draft.
    at_caret: Option<DiagramId>,
    /// The diagram whose nodes the keys move over.
    focused: Option<DiagramId>,
}

impl Drawings {
    /// Lets go of the drawings the document no longer shows, and gives back their images for the
    /// window to drop.
    pub(super) fn release_unshown(&mut self, keys: &HashSet<DrawingKey>) -> Vec<Arc<RenderImage>> {
        let mut released = Vec::new();
        self.drawn.retain(|key, drawn| {
            if keys.contains(key) {
                return true;
            }
            if let Drawn::Ready(image, _) = drawn {
                released.push(image.clone());
            }
            false
        });
        released
    }

    /// Lets go of every drawing, and gives back their images for the window to drop.
    pub(super) fn release_all(&mut self) -> Vec<Arc<RenderImage>> {
        self.drawn
            .drain()
            .filter_map(|(_, drawn)| match drawn {
                Drawn::Ready(image, _) => Some(image),
                _ => None,
            })
            .collect()
    }

    /// The keys neither drawn nor being drawn.
    pub(super) fn missing(&self, keys: HashSet<DrawingKey>) -> Vec<DrawingKey> {
        keys.into_iter()
            .filter(|key| !self.drawn.contains_key(key))
            .collect()
    }

    /// Keeps the task that draws the key until it finishes.
    pub(super) fn start(&mut self, key: DrawingKey, task: Task<()>) {
        self.drawn.insert(key, Drawn::Pending { _task: task });
    }

    /// Puts the drawing in place of its task, unless the document let go of it meanwhile.
    pub(super) fn finish(&mut self, key: &DrawingKey, drawn: Drawn) -> bool {
        match self.drawn.get_mut(key) {
            Some(slot) => {
                *slot = drawn;
                true
            }
            None => false,
        }
    }

    /// How many drawings are still being drawn.
    pub(super) fn pending(&self) -> usize {
        self.drawn
            .values()
            .filter(|drawn| matches!(drawn, Drawn::Pending { .. }))
            .count()
    }

    /// The image of the key and its nodes, once drawn.
    pub(super) fn ready(&self, key: &DrawingKey) -> Option<(&Arc<RenderImage>, &Nodes)> {
        match self.drawn.get(key) {
            Some(Drawn::Ready(image, nodes)) => Some((image, nodes)),
            _ => None,
        }
    }

    /// The zoom, pan and focused node of the diagram.
    pub(super) fn view(&self, diagram: &DiagramId) -> DiagramView {
        self.views.get(diagram).copied().unwrap_or_default()
    }

    fn view_mut(&mut self, diagram: &DiagramId) -> &mut DiagramView {
        self.views.entry(diagram.clone()).or_default()
    }

    /// Notes the drawn diagram the caret is on; leaving it lets go of its focused node.
    pub(super) fn set_at_caret(&mut self, diagram: Option<DiagramId>) {
        if self.at_caret == diagram {
            return;
        }
        if let Some(focused) = self.focused.take() {
            self.view_mut(&focused).node = None;
        }
        self.at_caret = diagram;
    }

    /// The key context the drawings add to the transcript's: on a diagram, or on one of its nodes.
    pub(super) fn key_context(&self) -> Option<&'static str> {
        if self.focused.is_some() {
            Some(NODE_CONTEXT)
        } else {
            self.at_caret.as_ref().map(|_| DIAGRAM_CONTEXT)
        }
    }

    /// Whether the occurrence of the diagram shows its source.
    pub(super) fn shows_source(&self, source: &str, occurrence: usize) -> bool {
        self.sources
            .get(source)
            .is_some_and(|shown| shown.contains(&occurrence))
    }

    /// Switches the occurrence of the diagram to its source or its drawing; whether that changed
    /// anything.
    pub(super) fn show_source(&mut self, source: &str, occurrence: usize, show: bool) -> bool {
        if show {
            self.sources
                .entry(source.to_owned())
                .or_default()
                .insert(occurrence)
        } else {
            self.sources
                .get_mut(source)
                .is_some_and(|shown| shown.remove(&occurrence))
        }
    }
}

impl ThreadView {
    /// Draws the diagrams and formulas the document shows, and lets go of the ones it no longer
    /// shows.
    pub(super) fn draw(
        &mut self,
        keys: HashSet<DrawingKey>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        for image in self.drawings.release_unshown(&keys) {
            cx.drop_image(image, Some(window));
        }
        let missing = self.drawings.missing(keys);
        if missing.is_empty() {
            return;
        }
        let theme = drawing::mermaid_theme(cx);
        for key in missing {
            let job = key.clone();
            let renderer = cx.svg_renderer();
            let theme = theme.clone();
            let task = cx.spawn_in(window, async move |this, cx| {
                let key = job.clone();
                let drawn = cx
                    .background_spawn(async move {
                        // A source the renderers choke on is shown as code, not a crash.
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            let svg = drawing::svg(&job, &theme)?;
                            let image = drawing::rasterize(&renderer, &svg)?;
                            let nodes = if job.kind == DrawingKind::Mermaid {
                                drawing::nodes(&svg).into()
                            } else {
                                Arc::default()
                            };
                            Ok((image, nodes))
                        }))
                        .unwrap_or_else(|_| Err("the renderer panicked".to_owned()))
                    })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    let drawn = match drawn {
                        Ok((image, nodes)) => Drawn::Ready(image, nodes),
                        Err(error) => {
                            tracing::debug!(%error, kind = ?key.kind, "a drawing did not render");
                            Drawn::Failed
                        }
                    };
                    if this.drawings.finish(&key, drawn) {
                        this.rendered.invalidate();
                        this.render_markdown(window, cx);
                        cx.notify();
                    }
                })
                .ok();
            });
            self.drawings.start(key, task);
        }
    }

    /// How many diagrams and formulas of the document are still being drawn.
    pub fn pending_drawings(&self) -> usize {
        self.drawings.pending()
    }

    /// Switches a diagram between its drawing ("Preview") and its source ("Source").
    pub fn show_drawing_source(
        &mut self,
        source: &str,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.show_drawing_occurrence_source(source, 0, show, window, cx);
    }

    fn show_drawing_occurrence_source(
        &mut self,
        source: &str,
        occurrence: usize,
        show: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.drawings.show_source(source, occurrence, show) {
            self.rendered.invalidate();
            self.render_markdown(window, cx);
            cx.notify();
        }
    }

    /// Notes the drawn diagram the caret is on, in the transcript above the draft and with nothing
    /// selected, as the reference's `MermaidDiagram` context.
    pub(super) fn note_diagram_at_caret(
        &mut self,
        text: &str,
        plan: &Preview,
        caret: Option<usize>,
        draft_start: usize,
    ) {
        let mut occurrences = HashMap::new();
        let mut at_caret = None;
        for block in &plan.code_blocks {
            if !drawing::is_mermaid(&block.language) {
                continue;
            }
            let source = &text[block.code.clone()];
            let occurrence = occurrences.entry(source).or_insert(0);
            let key = DrawingKey {
                kind: DrawingKind::Mermaid,
                source: source.to_owned(),
            };
            if let Some(caret) = caret
                && caret < draft_start
                && block.lines.start <= caret
                && caret <= block.lines.end
                && self.drawings.ready(&key).is_some()
                && !self.drawings.shows_source(source, *occurrence)
            {
                at_caret = Some((key.source, *occurrence));
            }
            *occurrence += 1;
        }
        self.drawings.set_at_caret(at_caret);
    }

    /// The keys of the diagram at the caret and of its nodes (#176).
    pub(super) fn with_diagram_actions(element: Div, cx: &Context<Self>) -> Div {
        element
            .on_action(cx.listener(|this, _: &FocusMermaidDiagram, _, cx| this.focus_diagram(cx)))
            .on_action(cx.listener(|this, _: &NextMermaidNode, _, cx| this.step_node(true, cx)))
            .on_action(cx.listener(|this, _: &PreviousMermaidNode, _, cx| {
                this.step_node(false, cx);
            }))
            .on_action(cx.listener(|this, _: &ExitMermaidDiagram, _, cx| this.exit_diagram(cx)))
    }

    /// ↩ on a diagram: focuses its first node.
    pub(super) fn focus_diagram(&mut self, cx: &mut Context<Self>) {
        let Some(diagram) = self.drawings.at_caret.clone() else {
            cx.propagate();
            return;
        };
        if self.diagram_nodes(&diagram) > 0 {
            self.drawings.view_mut(&diagram).node = Some(0);
            self.drawings.focused = Some(diagram);
            self.repaint_drawings(cx);
        }
    }

    /// ⇥ and ⇧⇥ on a node: focuses the next or the previous one, around the diagram.
    pub(super) fn step_node(&mut self, forward: bool, cx: &mut Context<Self>) {
        let Some(diagram) = self.drawings.focused.clone() else {
            cx.propagate();
            return;
        };
        let count = self.diagram_nodes(&diagram);
        let view = self.drawings.view_mut(&diagram);
        let node = view.node.unwrap_or(0);
        view.node = Some(if forward {
            (node + 1) % count
        } else {
            (node + count - 1) % count
        });
        self.repaint_drawings(cx);
    }

    /// ⎋ on a node: back to the diagram, with no node focused.
    pub(super) fn exit_diagram(&mut self, cx: &mut Context<Self>) {
        let Some(diagram) = self.drawings.focused.take() else {
            cx.propagate();
            return;
        };
        self.drawings.view_mut(&diagram).node = None;
        self.repaint_drawings(cx);
    }

    fn diagram_nodes(&self, diagram: &DiagramId) -> usize {
        let key = DrawingKey {
            kind: DrawingKind::Mermaid,
            source: diagram.0.clone(),
        };
        self.drawings
            .ready(&key)
            .map_or(0, |(_, nodes)| nodes.len())
    }

    /// Zooms the diagram by the factor around the point, from its frame's center.
    fn zoom_diagram(&mut self, diagram: &DiagramId, factor: f32, around: Point<f32>, laid: Laid) {
        self.drawings
            .view_mut(diagram)
            .pan_zoom
            .zoom_by(factor, around, laid.frame, laid.image);
    }

    /// Pans the diagram by where the pointer went since the drag's last move.
    fn drag_diagram(
        &mut self,
        diagram: &DiagramId,
        to: Point<Pixels>,
        laid: Laid,
        cx: &mut Context<Self>,
    ) {
        let Some(view) = self.drawings.views.get_mut(diagram) else {
            return;
        };
        let Some(from) = view.drag else {
            return;
        };
        view.drag = Some(to);
        let distance = to - from;
        view.pan_zoom.pan_by(
            point(f32::from(distance.x), f32::from(distance.y)),
            laid.frame,
            laid.image,
        );
        self.repaint_drawings(cx);
    }

    /// The frames read the drawings' state as they draw, so the editor draws them again.
    fn repaint_drawings(&self, cx: &mut Context<Self>) {
        let context = DiagramKeyContext(self.drawings.key_context());
        self.editor.update(cx, |editor, cx| {
            context.update(editor);
            cx.notify();
        });
        cx.notify();
    }

    /// The block of a diagram or a formula once it is drawn; before that, or when it does not
    /// draw, the caller shows it as code. `occurrences` counts the drawings of each kind, for
    /// their selectors.
    pub(super) fn drawn_block(
        &self,
        kind: DrawingKind,
        source: &str,
        highlights: &[(Range<usize>, HighlightStyle)],
        occurrences: &mut HashMap<DrawingKind, usize>,
        source_occurrence: usize,
        cx: &Context<Self>,
    ) -> Option<BlockKind> {
        let key = DrawingKey {
            kind,
            source: source.to_owned(),
        };
        let (image, nodes) = self.drawings.ready(&key)?;
        let occurrence = occurrences.entry(kind).or_insert(0);
        let block = BlockKind::Drawing(ShownDrawing {
            kind,
            image: image.clone(),
            nodes: nodes.clone(),
            showing_source: kind == DrawingKind::Mermaid
                && self.drawings.shows_source(source, source_occurrence),
            source: key.source,
            source_occurrence,
            highlights: highlights.to_vec(),
            occurrence: *occurrence,
            view: cx.entity().downgrade(),
        });
        *occurrence += 1;
        Some(block)
    }
}

/// A drawn diagram or formula as the transcript shows it.
#[derive(Clone)]
pub(super) struct ShownDrawing {
    kind: DrawingKind,
    image: Arc<RenderImage>,
    /// The boxes of a diagram's nodes, as fractions of the image.
    nodes: Nodes,
    /// Whether a diagram shows its source, under the "Source" tab.
    showing_source: bool,
    source: String,
    source_occurrence: usize,
    highlights: Vec<(Range<usize>, HighlightStyle)>,
    occurrence: usize,
    view: WeakEntity<ThreadView>,
}

impl ShownDrawing {
    /// The debug selector of its image: the first of a kind is plain, the next ones are numbered.
    fn selector(&self, name: &str) -> String {
        if self.occurrence == 0 {
            name.to_owned()
        } else {
            format!("{name}-{}", self.occurrence + 1)
        }
    }
}

/// The diagrams and formulas the preview shows drawn.
pub(super) fn drawing_keys(text: &str, plan: &Preview) -> HashSet<DrawingKey> {
    let diagrams = plan
        .code_blocks
        .iter()
        .filter(|block| drawing::is_mermaid(&block.language))
        .map(|block| DrawingKey {
            kind: DrawingKind::Mermaid,
            source: text[block.code.clone()].to_owned(),
        });
    let formulas = plan.formulas.iter().map(|formula| DrawingKey {
        kind: DrawingKind::Math,
        source: text[formula.formula.clone()].to_owned(),
    });
    diagrams.chain(formulas).collect()
}

/// A drawn diagram or formula. A diagram sits in its frame, with the reference's "Preview" and
/// "Source" tabs and its controls (#176).
pub(super) fn render_drawing(shown: &ShownDrawing, cx: &mut BlockContext) -> AnyElement {
    match shown.kind {
        DrawingKind::Math => render_formula(shown, cx),
        DrawingKind::Mermaid => render_diagram(shown, cx),
    }
}

fn render_formula(shown: &ShownDrawing, cx: &BlockContext) -> AnyElement {
    let gutter = cx.margins.gutter.full_width();
    let right = cx.window.rem_size();
    let size = drawing::display_size(&shown.image, (cx.max_width - gutter - right).max(px(1.)));
    div()
        .pl(gutter)
        .pr(right)
        .py(cx.line_height / 4.)
        .child(
            img(shown.image.clone())
                .debug_selector({
                    let selector = shown.selector("math-formula");
                    move || selector
                })
                .w(size.width)
                .h(size.height),
        )
        .into_any_element()
}

/// The sizes of a diagram's frame: the area under its header, and the diagram unscaled.
#[derive(Clone, Copy, Debug)]
struct Laid {
    frame: Size<f32>,
    image: Size<f32>,
}

fn render_diagram(shown: &ShownDrawing, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    let gutter = cx.margins.gutter.full_width();
    let right = cx.window.rem_size();
    // The frame's border takes a pixel on each side.
    let inside = (cx.max_width - gutter - right - px(2.)).max(px(1.));
    let frame = size(
        f32::from(inside),
        FRAME_SHARE * f32::from(cx.window.viewport_size().height),
    );
    let room = |side: f32| px((2.0f32.mul_add(-FRAME_PADDING, side)).max(1.));
    let image = drawing::fit_size(&shown.image, size(room(frame.width), room(frame.height)));
    let laid = Laid {
        frame,
        image: size(f32::from(image.width), f32::from(image.height)),
    };
    let diagram = (shown.source.clone(), shown.source_occurrence);
    let state = shown
        .view
        .upgrade()
        .map(|view| view.read(cx).drawings.view(&diagram))
        .unwrap_or_default();
    let body = if shown.showing_source {
        render_source(shown, line_height)
    } else {
        render_preview(shown, &diagram, state, laid)
    };
    div()
        .pl(gutter)
        .pr(right)
        .py(line_height / 4.)
        .child(
            v_flex()
                .debug_selector({
                    let selector = shown.selector("mermaid-frame");
                    move || selector
                })
                .w(px(laid.frame.width + 2.))
                .overflow_hidden()
                .rounded_md()
                .border_1()
                .border_color(color(style::BORDER))
                .bg(color(style::DIAGRAM_BACKGROUND))
                .child(render_header(shown, &diagram, state, laid))
                .child(body),
        )
        .into_any_element()
}

/// The tabs on the left and the controls on the right, as the reference's.
fn render_header(shown: &ShownDrawing, diagram: &DiagramId, state: DiagramView, laid: Laid) -> Div {
    let tab = |label: &'static str, source: bool| {
        let view = shown.view.clone();
        let diagram = diagram.clone();
        let name = if source {
            "mermaid-source-tab"
        } else {
            "mermaid-preview-tab"
        };
        div()
            .debug_selector({
                let selector = shown.selector(name);
                move || selector
            })
            .child(
                Button::new(
                    ElementId::Name(format!("{name}-{}", shown.occurrence).into()),
                    label,
                )
                .label_size(LabelSize::Small)
                .size(ButtonSize::Compact)
                .selected_style(ButtonStyle::Tinted(TintColor::Accent))
                .toggle_state(shown.showing_source == source)
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.show_drawing_occurrence_source(
                            &diagram.0, diagram.1, source, window, cx,
                        );
                    })
                    .ok();
                }),
            )
    };
    h_flex()
        .justify_between()
        .px_1()
        .py_0p5()
        .child(
            h_flex()
                .gap_0p5()
                .child(tab("Preview", false))
                .child(tab("Source", true)),
        )
        .child(render_controls(shown, diagram, state, laid))
}

/// "Fit to View" once the diagram moved, "+" and "−" over its preview, and "Copy Source".
fn render_controls(
    shown: &ShownDrawing,
    diagram: &DiagramId,
    state: DiagramView,
    laid: Laid,
) -> Div {
    let control = |name: &'static str, icon: IconName, tooltip: &'static str| {
        let button = IconButton::new(
            ElementId::Name(format!("{name}-{}", shown.occurrence).into()),
            icon,
        )
        .icon_size(IconSize::Small)
        .icon_color(Color::Muted);
        let button = if matches!(name, "mermaid-zoom-in" | "mermaid-zoom-out") {
            button.tooltip(move |_, cx| Tooltip::with_meta(tooltip, None, scroll_hint(), cx))
        } else {
            button.tooltip(Tooltip::text(tooltip))
        };
        (
            div().debug_selector({
                let selector = shown.selector(name);
                move || selector
            }),
            button,
        )
    };
    let update = |change: fn(&mut ThreadView, &DiagramId, Laid)| {
        let view = shown.view.clone();
        let diagram = diagram.clone();
        move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| {
                change(view, &diagram, laid);
                view.repaint_drawings(cx);
            })
            .ok();
        }
    };
    let mut controls = h_flex().gap_0p5();
    if !shown.showing_source {
        if !state.pan_zoom.is_default() {
            let (slot, button) = control("mermaid-reset", IconName::Crosshair, "Fit to View");
            controls = controls.child(slot.child(button.on_click(update(|view, diagram, _| {
                view.drawings.view_mut(diagram).pan_zoom = PanZoom::default();
            }))));
        }
        let (slot, button) = control("mermaid-zoom-in", IconName::Plus, "Zoom In");
        controls = controls.child(slot.child(button.on_click(update(|view, diagram, laid| {
            view.zoom_diagram(diagram, ZOOM_IN, Point::default(), laid);
        }))));
        let (slot, button) = control("mermaid-zoom-out", IconName::Dash, "Zoom Out");
        controls = controls.child(slot.child(button.on_click(update(|view, diagram, laid| {
            view.zoom_diagram(diagram, ZOOM_OUT, Point::default(), laid);
        }))));
    }
    let source = shown.source.clone();
    let (slot, button) = control("mermaid-copy-source", IconName::Copy, "Copy Source");
    controls = controls.child(slot.child(button.on_click(move |_, _, cx| {
        cx.write_to_clipboard(ClipboardItem::new_string(drawing::fenced_source(&source)));
    })));
    controls
}

/// The meta of the zoom buttons' tooltips, as the reference's.
const fn scroll_hint() -> &'static str {
    if cfg!(target_os = "macos") {
        "Holding ⌘ and scrolling also zooms"
    } else {
        "Holding Ctrl and scrolling also zooms"
    }
}

fn render_source(shown: &ShownDrawing, line_height: Pixels) -> AnyElement {
    div()
        .debug_selector({
            let selector = shown.selector("mermaid-source");
            move || selector
        })
        .w_full()
        .px_3()
        .py(line_height / 4.)
        .overflow_hidden()
        .font_family(CODE_FONT)
        .text_size(px(CODE_FONT_SIZE))
        .line_height(line_height)
        .text_color(color(style::TEXT))
        .child(StyledText::new(shown.source.clone()).with_highlights(shown.highlights.clone()))
        .into_any_element()
}

/// The diagram in the frame, scaled and moved by its zoom and pan, or centered on its focused
/// node with a ring around it. A drag pans it and ⌘-scroll zooms it at the pointer.
fn render_preview(
    shown: &ShownDrawing,
    diagram: &DiagramId,
    state: DiagramView,
    laid: Laid,
) -> AnyElement {
    let node = state.node.and_then(|node| shown.nodes.get(node).copied());
    let at = node.map_or_else(
        || state.pan_zoom.image_bounds(laid.frame, laid.image),
        |node| focused_image_bounds(node, laid),
    );
    let ring = node.map(|node| {
        let corner = at.origin
            + point(
                node.origin.x * at.size.width,
                node.origin.y * at.size.height,
            );
        Bounds::new(
            corner,
            size(
                node.size.width * at.size.width,
                node.size.height * at.size.height,
            ),
        )
    });
    let body = Rc::new(Cell::new(Bounds::<Pixels>::default()));
    let frame = div()
        .debug_selector({
            let selector = shown.selector("mermaid-body");
            move || selector
        })
        .relative()
        .w(px(laid.frame.width))
        .h(px(laid.frame.height))
        .overflow_hidden()
        .child(
            canvas(
                {
                    let body = body.clone();
                    move |bounds, _, _| body.set(bounds)
                },
                |_, (), _, _| {},
            )
            .absolute()
            .size_full(),
        )
        .child(
            img(shown.image.clone())
                .debug_selector({
                    let selector = shown.selector("mermaid-diagram");
                    move || selector
                })
                .absolute()
                .left(px(at.origin.x))
                .top(px(at.origin.y))
                .w(px(at.size.width))
                .h(px(at.size.height)),
        )
        .when_some(ring, |this, ring| {
            this.child(
                div()
                    .debug_selector(|| "mermaid-node-focus".to_owned())
                    .absolute()
                    .left(px(ring.origin.x - 2.))
                    .top(px(ring.origin.y - 2.))
                    .w(px(ring.size.width + 4.))
                    .h(px(ring.size.height + 4.))
                    .rounded_sm()
                    .border_2()
                    .border_color(color(style::ACCENT)),
            )
        });
    with_pointer(frame, &shown.view, diagram, laid, body).into_any_element()
}

/// Node navigation centers a node from the fitted preview without changing the manual zoom.
fn focused_image_bounds(node: Bounds<f32>, laid: Laid) -> Bounds<f32> {
    let available = (laid.frame.width - NODE_HORIZONTAL_PADDING).max(1.);
    let scale = (available / (node.size.width * laid.image.width)).min(1.);
    let image = size(laid.image.width * scale, laid.image.height * scale);
    let center = node.center();
    let origin = point(
        center.x.mul_add(-image.width, laid.frame.width * 0.5),
        center.y.mul_add(-image.height, laid.frame.height * 0.5),
    );
    Bounds::new(origin, image)
}

/// A drag pans the diagram, and ⌘-scroll zooms it at the pointer.
fn with_pointer(
    frame: Div,
    view: &WeakEntity<ThreadView>,
    diagram: &DiagramId,
    laid: Laid,
    body: Rc<Cell<Bounds<Pixels>>>,
) -> Div {
    let view = view.clone();
    let end_drag = {
        let view = view.clone();
        let diagram = diagram.clone();
        move |_: &gpui::MouseUpEvent, _: &mut Window, cx: &mut App| {
            view.update(cx, |view, _| {
                if let Some(state) = view.drawings.views.get_mut(&diagram) {
                    state.drag = None;
                }
            })
            .ok();
        }
    };
    frame
        .on_mouse_down(MouseButton::Left, {
            let view = view.clone();
            let diagram = diagram.clone();
            move |event, _, cx| {
                cx.stop_propagation();
                view.update(cx, |view, _| {
                    view.drawings.view_mut(&diagram).drag = Some(event.position);
                })
                .ok();
            }
        })
        .on_mouse_move({
            let view = view.clone();
            let diagram = diagram.clone();
            move |event, _, cx| {
                if event.pressed_button == Some(MouseButton::Left) {
                    view.update(cx, |view, cx| {
                        view.drag_diagram(&diagram, event.position, laid, cx);
                    })
                    .ok();
                }
            }
        })
        .on_mouse_up(MouseButton::Left, end_drag.clone())
        .on_mouse_up_out(MouseButton::Left, end_drag)
        .on_scroll({
            let diagram = diagram.clone();
            move |event, _, cx| {
                if !event.modifiers.secondary(cx) {
                    return;
                }
                cx.stop_propagation();
                let delta = f32::from(event.delta.pixel_delta(px(16.)).y);
                let factor = SCROLL_ZOOM.mul_add(delta, 1.0).max(0.1);
                let from = event.position - body.get().center();
                let around = point(f32::from(from.x), f32::from(from.y));
                view.update(cx, |view, cx| {
                    view.zoom_diagram(&diagram, factor, around, laid);
                    view.repaint_drawings(cx);
                })
                .ok();
            }
        })
}

#[cfg(test)]
#[path = "drawings_tests.rs"]
mod tests;
