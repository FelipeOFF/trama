//! The look of the app (L10).
//!
//! The "Trama One Dark" theme has the reference colors measured in
//! `docs/research/m6-reference-ui-tech.md` §3.2, and the fonts are IBM Plex Sans (`.ZedSans`)
//! and Lilex (`.ZedMono`), embedded by Zed's `assets` crate.

use gpui::{Hsla, rgb};

/// The theme, a Zed theme family document.
pub const THEME: &[u8] = include_bytes!("../assets/themes/trama-one.json");
/// The theme's name, as the settings pick it.
pub const THEME_NAME: &str = "Trama One Dark";

/// The interface and prose font, IBM Plex Sans.
pub const PROSE_FONT: &str = ".ZedSans";

pub const CONTENT_BACKGROUND: u32 = 0x0013_1519;
pub const SIDEBAR_BACKGROUND: u32 = 0x0019_1c20;
pub const TITLE_BAR_BACKGROUND: u32 = 0x0017_191d;
pub const BORDER: u32 = 0x0025_292f;
/// The dividers of the main window, between the sidebar and the content and under the title bars.
pub const BORDER_VARIANT: u32 = 0x0028_2c31;
/// The card of a terminal command, a little darker than the content.
pub const TERMINAL_BACKGROUND: u32 = 0x0011_1216;
pub const ELEMENT_BACKGROUND: u32 = 0x0021_2329;
pub const CODE_BACKGROUND: u32 = 0x0022_2429;
pub const ROW_SELECTED: u32 = 0x0027_2c32;
pub const ROW_HOVER: u32 = 0x0021_2429;
pub const TEXT: u32 = 0x00de_e0e2;
pub const TEXT_MUTED: u32 = 0x00ad_b1b7;
/// Small tertiary text, as the "18ms" of a command's card in image 3.
pub const TEXT_TERTIARY: u32 = 0x007e_8086;
/// The text of a failed command's output.
pub const TEXT_ERROR: u32 = 0x00e0_6c75;
pub const TEXT_PLACEHOLDER: u32 = 0x0087_8d96;
pub const ACCENT: u32 = 0x0073_ade8;
pub const SEND_ENABLED: u32 = 0x0072_a4ef;
pub const SEND_DISABLED: u32 = 0x009b_a2ab;
/// The icon of an active button of the right-side drawer, as the reference's (image 6).
pub const ACTIVE_ICON: u32 = 0x0085_aef9;
/// The tint of a highlighted excerpt in the transcript (#149).
pub const HIGHLIGHT_BACKGROUND: u32 = 0x003d_3522;
/// The accent of a comment on the transcript (#177): the underline of its excerpt and the bar of
/// its card, orange as the reference's.
pub const COMMENT_ACCENT: u32 = 0x00d0_6a4c;
/// The tint under a commented excerpt.
pub const COMMENT_BACKGROUND: u32 = 0x003b_2a26;
/// The mark beside a highlight in the Highlights panel.
pub const HIGHLIGHT_BORDER: u32 = 0x00e5_c07b;
/// The inside of a diagram's frame: the reference's code block background (#176).
pub const DIAGRAM_BACKGROUND: u32 = 0x000f_1112;
/// The colors of a diagram's nodes, in the reference's order (#176).
///
/// Blue, indigo, amber, purple, teal, red, yellow and orange. The indigo is measured from the
/// print of 28/11; the others are the theme's player colors.
pub const DIAGRAM_ACCENTS: [u32; 8] = [
    0x0073_ade8,
    0x0052_54b9,
    0x00bf_956a,
    0x00b4_77cf,
    0x006e_b4bf,
    0x00d0_7277,
    0x00de_c184,
    0x00be_5046,
];
/// The τ of the empty center, faint on the content background.
pub const LOGO: u32 = 0x002a_2d33;

/// The color of a tag's dot and name (#145).
pub const fn tag_color(color: trama_core::TagColor) -> u32 {
    use trama_core::TagColor;
    match color {
        TagColor::Orange => 0x00d1_9a66,
        TagColor::Pink => 0x00e2_7aa8,
        TagColor::Lime => 0x00a3_c95f,
        TagColor::Purple => 0x00b0_83e8,
        TagColor::Amber => 0x00e5_c07b,
        TagColor::Red => 0x00e0_6c75,
        TagColor::Blue => 0x0061_afef,
        TagColor::Gray => 0x008b_929b,
    }
}

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// User settings for the Zed crates: the theme, the fonts and an editor without the code-editor
/// chrome.
pub const SETTINGS: &str = r#"{
  "theme": { "mode": "dark", "dark": "Trama One Dark", "light": "Trama One Dark" },
  "ui_font_family": ".ZedSans",
  "ui_font_size": 16,
  "buffer_font_family": ".ZedMono",
  "buffer_font_size": 15,
  "cursor_blink": false,
  "current_line_highlight": "none",
  "show_wrap_guides": false,
  "scrollbar": { "show": "never" },
  "gutter": { "folds": false }
}"#;
