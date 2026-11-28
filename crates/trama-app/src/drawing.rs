//! The drawn blocks of the transcript (#148, L36): Mermaid diagrams and display formulas.
//!
//! As in the reference, a diagram goes through Zed's `mermaid_render` (over `merman`) in the
//! theme's colors, and a formula through `RaTeX` with the embedded `KaTeX` fonts. Both come out as
//! SVG, which GPUI's renderer rasterizes away from the main thread. A source that does not draw
//! leaves the block as code.

use std::sync::Arc;

use gpui::{
    App, DevicePixels, Hsla, RenderImage, SMOOTH_SVG_SCALE_FACTOR, Size, SvgSize, px, size,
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
    Pending { _task: gpui::Task<()> },
    Ready(Arc<RenderImage>),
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
    let (width, height) = view_box_dimensions(&root)?;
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

fn view_box_dimensions(root: &BytesStart<'_>) -> Option<(f32, f32)> {
    let view_box = root.try_get_attribute("viewBox").ok()??;
    let mut dimensions = std::str::from_utf8(&view_box.value)
        .ok()?
        .split_ascii_whitespace()
        .skip(2);
    let width = dimensions.next()?.parse::<f32>().ok()?;
    let height = dimensions.next()?.parse::<f32>().ok()?;
    (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
        .then_some((width, height))
}

/// The size a drawn image takes in the transcript: its own, shrunk to fit the column.
pub fn display_size(image: &RenderImage, max_width: Pixels) -> Size<Pixels> {
    let device = image.size(0);
    #[allow(
        clippy::cast_precision_loss,
        reason = "a drawing is far smaller than the 2^24 pixels an `f32` holds exactly"
    )]
    let (width, height) = (
        device.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
        device.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
    );
    let fit = (f32::from(max_width) / width).min(1.0);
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

/// The theme of the diagrams, from the app's theme, as Zed builds it for its own markdown.
///
/// The lines and arrows take the muted text color, since the border's is too faint against the
/// background (1.25:1); they keep at least [`LINE_CONTRAST`].
pub fn mermaid_theme(cx: &App) -> mermaid_render::MermaidTheme {
    let theme = cx.theme();
    let colors = theme.colors();
    let background = style::color(style::CONTENT_BACKGROUND);
    let line_color = readable(&[colors.text_muted, colors.text], background);
    let players = theme.players();
    let git_branch_colors = std::array::from_fn(|index| players.0[index % players.0.len()].cursor);
    mermaid_render::MermaidTheme {
        dark_mode: !theme.appearance.is_light(),
        font_family: format!(
            "{}, sans-serif",
            gpui::font_name_with_fallbacks(style::PROSE_FONT, "system-ui")
        ),
        background: style::color(style::CONTENT_BACKGROUND),
        primary_color: colors.surface_background,
        primary_text_color: colors.text,
        primary_border_color: colors.border,
        secondary_color: colors.element_background,
        tertiary_color: colors.ghost_element_hover,
        line_color,
        text_color: colors.text,
        edge_label_background: style::color(style::CONTENT_BACKGROUND),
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
        accent_colors: players
            .0
            .iter()
            .map(|player| mermaid_render::AccentColor {
                foreground: player.cursor,
                background: player.background,
            })
            .collect(),
    }
}
