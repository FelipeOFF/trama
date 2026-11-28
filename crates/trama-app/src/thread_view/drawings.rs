//! The Mermaid diagrams and the formulas of the document (#148): the ones drawn or being drawn,
//! and the diagrams the person switched to their source.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

use editor::display_map::BlockContext;
use gpui::{ElementId, HighlightStyle, RenderImage, StyledText, Task, WeakEntity, img};
use ui::prelude::*;

use super::{BlockKind, CODE_FONT, CODE_FONT_SIZE, ThreadView};
use crate::drawing::{self, DrawingKey, DrawingKind, Drawn};
use crate::markdown::Preview;
use crate::style::{self, color};

/// The view's drawings, by kind and source.
#[derive(Default)]
pub(super) struct Drawings {
    drawn: HashMap<DrawingKey, Drawn>,
    /// The occurrences of each diagram source the person switched to Source.
    sources: HashMap<String, HashSet<usize>>,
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
            if let Drawn::Ready(image) = drawn {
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
                Drawn::Ready(image) => Some(image),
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

    /// The image of the key, once drawn.
    pub(super) fn ready(&self, key: &DrawingKey) -> Option<&Arc<RenderImage>> {
        match self.drawn.get(key) {
            Some(Drawn::Ready(image)) => Some(image),
            _ => None,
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
                            drawing::svg(&job, &theme)
                                .and_then(|svg| drawing::rasterize(&renderer, &svg))
                        }))
                        .unwrap_or_else(|_| Err("the renderer panicked".to_owned()))
                    })
                    .await;
                this.update_in(cx, |this, window, cx| {
                    let drawn = match drawn {
                        Ok(image) => Drawn::Ready(image),
                        Err(error) => {
                            tracing::debug!(%error, kind = ?key.kind, "a drawing did not render");
                            Drawn::Failed
                        }
                    };
                    if this.drawings.finish(&key, drawn) {
                        this.rendered = None;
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
            self.rendered = None;
            self.render_markdown(window, cx);
            cx.notify();
        }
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
        let image = self.drawings.ready(&key)?;
        let occurrence = occurrences.entry(kind).or_insert(0);
        let block = BlockKind::Drawing(ShownDrawing {
            kind,
            image: image.clone(),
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

/// A drawn diagram or formula. A diagram has the reference's "Preview" and "Source" tabs.
pub(super) fn render_drawing(shown: &ShownDrawing, cx: &mut BlockContext) -> AnyElement {
    let line_height = cx.line_height;
    let gutter = cx.margins.gutter.full_width();
    let right = cx.window.rem_size();
    let tab = |label: &'static str, source: bool| {
        let view = shown.view.clone();
        let diagram = shown.source.clone();
        let occurrence = shown.source_occurrence;
        let selected = shown.showing_source == source;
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
                .toggle_state(selected)
                .on_click(move |_, window, cx| {
                    view.update(cx, |view, cx| {
                        view.show_drawing_occurrence_source(
                            &diagram, occurrence, source, window, cx,
                        );
                    })
                    .ok();
                }),
            )
    };
    let body = if shown.showing_source {
        div()
            .debug_selector({
                let selector = shown.selector("mermaid-source");
                move || selector
            })
            .w_full()
            .flex_1()
            .px_3()
            .py(line_height / 4.)
            .overflow_hidden()
            .rounded_md()
            .border_1()
            .border_color(color(style::BORDER))
            .bg(color(style::CODE_BACKGROUND))
            .font_family(CODE_FONT)
            .text_size(px(CODE_FONT_SIZE))
            .line_height(line_height)
            .text_color(color(style::TEXT))
            .child(StyledText::new(shown.source.clone()).with_highlights(shown.highlights.clone()))
            .into_any_element()
    } else {
        let size = drawing::display_size(&shown.image, (cx.max_width - gutter - right).max(px(1.)));
        let name = match shown.kind {
            DrawingKind::Mermaid => "mermaid-diagram",
            DrawingKind::Math => "math-formula",
        };
        img(shown.image.clone())
            .debug_selector({
                let selector = shown.selector(name);
                move || selector
            })
            .w(size.width)
            .h(size.height)
            .into_any_element()
    };
    v_flex()
        .pl(gutter)
        .pr(right)
        .when(shown.kind == DrawingKind::Mermaid, |this| {
            this.child(
                h_flex()
                    .h(line_height)
                    .gap_0p5()
                    .child(tab("Preview", false))
                    .child(tab("Source", true)),
            )
        })
        .child(div().py(line_height / 4.).child(body))
        .into_any_element()
}

#[cfg(test)]
#[path = "drawings_tests.rs"]
mod tests;
