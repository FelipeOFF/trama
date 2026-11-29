//! The drawn blocks of the transcript (#148, L36): Mermaid diagrams and display formulas.
//!
//! As in the reference, a diagram goes through Zed's `mermaid_render` (over `merman`) in the
//! theme's colors, and a formula through `RaTeX` with the embedded `KaTeX` fonts. Both come out as
//! SVG, which GPUI's renderer rasterizes away from the main thread. A source that does not draw
//! leaves the block as code.

use std::sync::Arc;

use gpui::{
    App, Bounds, DevicePixels, Hsla, Point, RenderImage, SMOOTH_SVG_SCALE_FACTOR, Size, SvgSize,
    point, px, size,
};
use quick_xml::{
    Reader,
    events::{BytesStart, Event},
};
use ratex_layout::{LayoutOptions, layout, to_display_list, validate_layout};
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{color::Color as MathColor, math_style::MathStyle};
use ui::prelude::*;

use crate::style;

/// The kind of drawing a block of the transcript asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DrawingKind {
    Mermaid,
    Math,
}

/// One drawing to make: its kind and its source, the diagram's text or the formula's LaTeX.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct DrawingKey {
    pub kind: DrawingKind,
    pub source: String,
}

/// The cached image or its render task. Dropping a pending entry cancels its task.
#[derive(Debug)]
pub enum Drawn {
    Pending {
        _task: gpui::Task<()>,
    },
    /// The image, and the boxes of a diagram's nodes as fractions of it (#176).
    Ready(Arc<RenderImage>, Arc<[Bounds<f32>]>),
    Failed,
}

/// Whether a code fence's language asks for a Mermaid diagram (`mermaid`, with any words after it).
pub fn is_mermaid(language: &str) -> bool {
    language
        .split_whitespace()
        .next()
        .is_some_and(|word| word.eq_ignore_ascii_case("mermaid"))
}

/// The text size of a display formula, in pixels: `KaTeX`'s display size over the 15 px prose.
const MATH_FONT_SIZE: f64 = 18.0;
/// The space around a formula, in pixels.
const MATH_PADDING: f64 = 2.0;
/// The largest drawing in the transcript, in logical pixels.
const MAX_WIDTH: f32 = 640.0;
const MAX_HEIGHT: f32 = 480.0;

/// The SVG of the drawing, in the app's theme.
pub fn svg(key: &DrawingKey, theme: &mermaid_render::MermaidTheme) -> Result<String, String> {
    match key.kind {
        DrawingKind::Mermaid => {
            mermaid_render::render_to_svg(&key.source, theme).map_err(|error| format!("{error:#}"))
        }
        DrawingKind::Math => math_svg(&key.source),
    }
}

/// The SVG of a display formula, its glyphs drawn as paths with the embedded `KaTeX` fonts.
pub fn math_svg(latex: &str) -> Result<String, String> {
    let nodes = ratex_parser::parser::parse(latex).map_err(|error| error.to_string())?;
    let text = gpui::Rgba::from(style::color(style::TEXT));
    let options = LayoutOptions::default()
        .with_style(MathStyle::Display)
        .with_color(MathColor::rgb(text.r, text.g, text.b));
    let laid_out = layout(&nodes, &options);
    validate_layout(&laid_out)?;
    let list = to_display_list(&laid_out);
    Ok(render_to_svg(
        &list,
        &SvgOptions {
            font_size: MATH_FONT_SIZE,
            padding: MATH_PADDING,
            stroke_width: 1.0,
            embed_glyphs: true,
            font_dir: String::new(),
        },
    ))
}

/// Draws the SVG at 2× the display size, bounding the allocation before rasterizing.
pub fn rasterize(renderer: &gpui::SvgRenderer, svg: &str) -> Result<Arc<RenderImage>, String> {
    let size = raster_size(svg).ok_or_else(|| "the SVG has no valid viewBox".to_owned())?;
    let parsed = renderer
        .parse_svg(svg.as_bytes())
        .map_err(|error| error.to_string())?;
    renderer
        .render_parsed(&parsed, SvgSize::ExactSize(size))
        .map_err(|error| error.to_string())
}

fn raster_size(svg: &str) -> Option<Size<DevicePixels>> {
    let mut reader = Reader::from_str(svg);
    let root = loop {
        match reader.read_event().ok()? {
            Event::Start(root) | Event::Empty(root) => break root,
            Event::Eof => return None,
            _ => {}
        }
    };
    let [_, _, width, height] = view_box(&root)?;
    // RaTeX emits viewport dimensions in points, while Mermaid uses pixels or percentages.
    let units = if root
        .try_get_attribute("width")
        .ok()?
        .is_some_and(|attr| attr.value.ends_with(b"pt"))
    {
        4.0 / 3.0
    } else {
        1.0
    };
    let scale = (MAX_WIDTH / width).min(MAX_HEIGHT / height).min(units);
    #[allow(
        clippy::cast_possible_truncation,
        reason = "the scaled dimensions are positive and bounded by twice the display size"
    )]
    let device = |axis: f32| DevicePixels((axis * scale * SMOOTH_SVG_SCALE_FACTOR).max(1.0) as i32);
    Some(size(device(width), device(height)))
}

/// The `viewBox` of the SVG's root: its left, top, width and height, with a positive size.
fn view_box(root: &BytesStart<'_>) -> Option<[f32; 4]> {
    let view_box = root.try_get_attribute("viewBox").ok()??;
    let numbers = numbers(std::str::from_utf8(&view_box.value).ok()?);
    let [left, top, width, height] = numbers.get(..4)?.try_into().ok()?;
    (width > 0.0 && height > 0.0).then_some([left, top, width, height])
}

/// The finite numbers of an attribute, apart by spaces, commas or path commands.
fn numbers(value: &str) -> Vec<f32> {
    value
        .split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+' | 'e' | 'E')))
        .filter_map(|token| token.parse::<f32>().ok())
        .filter(|number| number.is_finite())
        .collect()
}

/// The size a drawn image takes in the transcript: its own, shrunk to fit the column.
pub fn display_size(image: &RenderImage, max_width: Pixels) -> Size<Pixels> {
    fit_size(image, size(max_width, Pixels::MAX))
}

/// The image's own size, shrunk to fit the box, as a diagram fits its frame (#176).
pub fn fit_size(image: &RenderImage, max: Size<Pixels>) -> Size<Pixels> {
    let device = image.size(0);
    #[allow(
        clippy::cast_precision_loss,
        reason = "a drawing is far smaller than the 2^24 pixels an `f32` holds exactly"
    )]
    let (width, height) = (
        device.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
        device.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
    );
    let fit = (f32::from(max.width) / width)
        .min(f32::from(max.height) / height)
        .min(1.0);
    size(px(width * fit), px(height * fit))
}

/// The contrast the lines and arrows of a diagram keep against its background, as WCAG asks of
/// the parts of a graphic.
pub const LINE_CONTRAST: f32 = 3.0;

/// The contrast ratio of two opaque colors, from 1 to 21, as WCAG measures it.
pub fn contrast_ratio(one: Hsla, other: Hsla) -> f32 {
    let (lighter, darker) = {
        let (a, b) = (luminance(one), luminance(other));
        if a >= b { (a, b) } else { (b, a) }
    };
    (lighter + 0.05) / (darker + 0.05)
}

fn luminance(color: Hsla) -> f32 {
    let rgb = color.to_rgb();
    let channel = |value: f32| {
        if value <= 0.039_28 {
            value / 12.92
        } else {
            ((value + 0.055) / 1.055).powf(2.4)
        }
    };
    0.0722f32.mul_add(
        channel(rgb.b),
        0.2126f32.mul_add(channel(rgb.r), 0.7152 * channel(rgb.g)),
    )
}

/// The first of the colors that keeps [`LINE_CONTRAST`] against the background, or the last.
fn readable(choices: &[Hsla], background: Hsla) -> Hsla {
    choices
        .iter()
        .copied()
        .find(|color| contrast_ratio(*color, background) >= LINE_CONTRAST)
        .or_else(|| choices.last().copied())
        .unwrap_or(background)
}

/// The theme of the diagrams, from the app's theme, as Zed builds it for its own markdown, over
/// the frame's background and with the reference's node colors (#176).
///
/// The lines and arrows take the muted text color, since the border's is too faint against the
/// background (1.25:1); they keep at least [`LINE_CONTRAST`].
pub fn mermaid_theme(cx: &App) -> mermaid_render::MermaidTheme {
    let theme = cx.theme();
    let colors = theme.colors();
    let background = style::color(style::DIAGRAM_BACKGROUND);
    let line_color = readable(&[colors.text_muted, colors.text], background);
    let players = theme.players();
    let git_branch_colors = std::array::from_fn(|index| players.0[index % players.0.len()].cursor);
    mermaid_render::MermaidTheme {
        dark_mode: !theme.appearance.is_light(),
        font_family: format!(
            "{}, sans-serif",
            gpui::font_name_with_fallbacks(style::PROSE_FONT, "system-ui")
        ),
        background,
        primary_color: colors.surface_background,
        primary_text_color: colors.text,
        primary_border_color: colors.border,
        secondary_color: colors.element_background,
        tertiary_color: colors.ghost_element_hover,
        line_color,
        text_color: colors.text,
        edge_label_background: background,
        cluster_background: colors.panel_background,
        cluster_border: colors.border_variant,
        note_background: colors.surface_background,
        note_border: colors.border_variant,
        actor_background: colors.element_background,
        actor_border: colors.border,
        activation_background: colors.ghost_element_hover,
        activation_border: colors.border,
        git_branch_colors,
        git_branch_label_colors: git_branch_colors.map(mermaid_render::text_color_for_background),
        er_attr_bg_odd: colors.surface_background,
        er_attr_bg_even: colors.element_background,
        error_color: theme.status().error,
        warning_color: theme.status().warning,
        accent_colors: style::DIAGRAM_ACCENTS
            .iter()
            .map(|accent| mermaid_render::AccentColor {
                foreground: style::color(*accent),
                background: style::color(*accent),
            })
            .collect(),
    }
}

/// The boxes of a diagram's nodes (#176), as fractions of its `viewBox`, in reading order.
///
/// The order is top to bottom, then left to right. A node is a group of class `node` with a
/// shape inside it, as Mermaid draws them, moved by the `translate` of its groups.
pub fn nodes(svg: &str) -> Vec<Bounds<f32>> {
    let mut reader = Reader::from_str(svg);
    let mut view = None;
    // The offset of each open element, and the node it opens.
    let mut open: Vec<(Point<f32>, Option<usize>)> = Vec::new();
    let mut boxes: Vec<Option<Bounds<f32>>> = Vec::new();
    loop {
        let (element, empty) = match reader.read_event() {
            Ok(Event::Start(element)) => (element, false),
            Ok(Event::Empty(element)) => (element, true),
            Ok(Event::End(_)) => {
                open.pop();
                continue;
            }
            Ok(Event::Eof) | Err(_) => break,
            Ok(_) => continue,
        };
        if view.is_none() {
            view = view_box(&element);
        }
        let parent = open
            .last()
            .map_or_else(Point::default, |(offset, _)| *offset);
        let offset = parent + translate(&element);
        if let Some(shape) = shape_box(&element) {
            let node = open.iter().rev().find_map(|(_, node)| *node);
            if let Some(slot) = node.and_then(|node| boxes.get_mut(node))
                && slot.is_none()
            {
                *slot = Some(Bounds::new(parent + shape.origin, shape.size));
            }
        }
        if !empty {
            let node = is_node(&element).then(|| {
                boxes.push(None);
                boxes.len() - 1
            });
            open.push((offset, node));
        }
    }
    let Some([left, top, width, height]) = view else {
        return Vec::new();
    };
    let mut nodes: Vec<Bounds<f32>> = boxes
        .into_iter()
        .flatten()
        .map(|shape| {
            Bounds::new(
                point(
                    (shape.origin.x - left) / width,
                    (shape.origin.y - top) / height,
                ),
                size(shape.size.width / width, shape.size.height / height),
            )
        })
        .collect();
    nodes.sort_by(|a, b| {
        let key = |node: &Bounds<f32>| (node.center().y, node.center().x);
        key(a)
            .partial_cmp(&key(b))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    nodes
}

/// Whether the element is a node of the diagram: a group of class `node`, not the text Mermaid
/// draws in place of a label it cannot show.
fn is_node(element: &BytesStart<'_>) -> bool {
    element.name().as_ref() == b"g"
        && attribute(element, "class")
            .is_some_and(|class| class.split_ascii_whitespace().any(|word| word == "node"))
        && attribute(element, "data-merman-foreignobject").is_none()
}

fn attribute(element: &BytesStart<'_>, name: &str) -> Option<String> {
    let value = element.try_get_attribute(name).ok()??;
    Some(String::from_utf8_lossy(&value.value).into_owned())
}

/// The `translate` of the element's `transform`, or none.
fn translate(element: &BytesStart<'_>) -> Point<f32> {
    attribute(element, "transform")
        .and_then(|transform| {
            let inner = transform.split("translate(").nth(1)?.split(')').next()?;
            let numbers = numbers(inner);
            Some(point(
                *numbers.first()?,
                numbers.get(1).copied().unwrap_or(0.0),
            ))
        })
        .unwrap_or_default()
}

/// The box of a shape in its own coordinates: a rectangle, a circle, an ellipse, a polygon or a
/// path, from the numbers of its points.
fn shape_box(element: &BytesStart<'_>) -> Option<Bounds<f32>> {
    let number = |name| attribute(element, name).and_then(|value| value.trim().parse::<f32>().ok());
    let shape = match element.name().as_ref() {
        b"rect" => Bounds::new(
            point(number("x").unwrap_or(0.0), number("y").unwrap_or(0.0)),
            size(number("width")?, number("height")?),
        ),
        b"circle" | b"ellipse" => {
            let center = point(number("cx").unwrap_or(0.0), number("cy").unwrap_or(0.0));
            let radius = number("r");
            let (x, y) = (
                radius.or_else(|| number("rx"))?,
                radius.or_else(|| number("ry"))?,
            );
            Bounds::new(center - point(x, y), size(2.0 * x, 2.0 * y))
        }
        b"polygon" | b"path" => {
            let name = if element.name().as_ref() == b"path" {
                "d"
            } else {
                "points"
            };
            let numbers = numbers(&attribute(element, name)?);
            let points: Vec<Point<f32>> = numbers
                .as_chunks::<2>()
                .0
                .iter()
                .map(|[x, y]| point(*x, *y))
                .collect();
            let first = *points.first()?;
            let (low, high) = points.iter().fold((first, first), |(low, high), p| {
                (
                    point(low.x.min(p.x), low.y.min(p.y)),
                    point(high.x.max(p.x), high.y.max(p.y)),
                )
            });
            Bounds::from_corners(low, high)
        }
        _ => return None,
    };
    (shape.size.width > 0.0 && shape.size.height > 0.0).then_some(shape)
}

/// The zoom of a diagram in its frame, as the reference's: from half to six times its size.
pub const MIN_ZOOM: f32 = 0.5;
pub const MAX_ZOOM: f32 = 6.0;
/// What "+" and "−" multiply the zoom by.
pub const ZOOM_IN: f32 = 1.25;
pub const ZOOM_OUT: f32 = 0.8;
/// The part of the frame a panned diagram always covers.
const KEPT_IN_VIEW: f32 = 0.2;

/// The zoom and pan of a diagram in its frame (#176), as the reference's `PanZoom`: the diagram
/// is centered in the frame, scaled by the zoom and moved by the offset.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PanZoom {
    pub zoom: f32,
    pub offset: Point<f32>,
}

impl Default for PanZoom {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            offset: Point::default(),
        }
    }
}

impl PanZoom {
    /// Whether the diagram is as it first shows: unscaled and in the middle.
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }

    /// Scales the diagram by the factor, within the zoom's limits, keeping the point under
    /// `around` (from the frame's center) still.
    pub fn zoom_by(&mut self, factor: f32, around: Point<f32>, frame: Size<f32>, image: Size<f32>) {
        let zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        let moved = 1.0 - zoom / self.zoom;
        self.zoom = zoom;
        self.offset = self.offset + (around - self.offset) * moved;
        self.clamp(frame, image);
    }

    /// Moves the diagram by the distance, keeping part of it in the frame.
    pub fn pan_by(&mut self, distance: Point<f32>, frame: Size<f32>, image: Size<f32>) {
        self.offset += distance;
        self.clamp(frame, image);
    }

    /// The same zoom, with the diagram's point (from its center, unscaled) in the frame's center
    /// as far as the frame lets it, as a focused node shows.
    #[must_use]
    pub fn centered_on(&self, at: Point<f32>) -> Self {
        Self {
            zoom: self.zoom,
            offset: point(-at.x * self.zoom, -at.y * self.zoom),
        }
    }

    /// Where the image of the given size goes in the frame.
    pub fn image_bounds(&self, frame: Size<f32>, image: Size<f32>) -> Bounds<f32> {
        let mut shown = *self;
        shown.clamp(frame, image);
        let scaled = size(image.width * self.zoom, image.height * self.zoom);
        let origin = point(
            (frame.width - scaled.width).mul_add(0.5, shown.offset.x),
            (frame.height - scaled.height).mul_add(0.5, shown.offset.y),
        );
        Bounds::new(origin, scaled)
    }

    /// Keeps the diagram over at least a fifth of the frame on each axis.
    fn clamp(&mut self, frame: Size<f32>, image: Size<f32>) {
        let limit = |frame: f32, image: f32| {
            frame
                .mul_add(-KEPT_IN_VIEW, image.mul_add(self.zoom, frame) * 0.5)
                .max(0.0)
        };
        let (x, y) = (
            limit(frame.width, image.width),
            limit(frame.height, image.height),
        );
        self.offset = point(self.offset.x.clamp(-x, x), self.offset.y.clamp(-y, y));
    }
}

/// The text "Copy Source" puts in the clipboard: the diagram as a Mermaid block.
pub fn fenced_source(source: &str) -> String {
    let newline = if source.ends_with('\n') { "" } else { "\n" };
    format!("```mermaid\n{source}{newline}```")
}
