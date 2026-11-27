//! The drawn blocks of the transcript (#148, L36): Mermaid diagrams and display formulas.
//!
//! As in the reference, a diagram goes through Zed's `mermaid_render` (over `merman`) in the
//! theme's colors, and a formula through `RaTeX` with the embedded `KaTeX` fonts. Both come out as
//! SVG, which GPUI's renderer rasterizes away from the main thread. A source that does not draw
//! leaves the block as code.

use std::sync::Arc;

use gpui::{App, RenderImage, SMOOTH_SVG_SCALE_FACTOR, Size, px, size};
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

/// How a drawing stands: still drawing, drawn, or not drawable, with why.
#[derive(Clone, Debug)]
pub enum Drawn {
    Pending,
    Ready(Arc<RenderImage>),
    Failed(String),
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

/// Draws the SVG to an image at the screen's density.
pub fn rasterize(renderer: &gpui::SvgRenderer, svg: &str) -> Result<Arc<RenderImage>, String> {
    let parsed = renderer
        .parse_svg(svg.as_bytes())
        .map_err(|error| error.to_string())?;
    renderer
        .render_parsed(&parsed, 1.0)
        .map_err(|error| error.to_string())
}

/// The size a drawn image takes in the transcript: its own, shrunk to fit the column.
pub fn display_size(image: &RenderImage, max_width: f32, max_height: f32) -> Size<Pixels> {
    let device = image.size(0);
    // A drawing is far smaller than the 2^24 pixels an `f32` holds exactly.
    #[allow(clippy::cast_precision_loss)]
    let (width, height) = (
        device.width.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
        device.height.0 as f32 / SMOOTH_SVG_SCALE_FACTOR,
    );
    let fit = (max_width / width).min(max_height / height).min(1.0);
    size(px(width * fit), px(height * fit))
}

/// The theme of the diagrams, from the app's theme, as Zed builds it for its own markdown.
pub fn mermaid_theme(cx: &App) -> mermaid_render::MermaidTheme {
    let theme = cx.theme();
    let colors = theme.colors();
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
        line_color: colors.border,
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
