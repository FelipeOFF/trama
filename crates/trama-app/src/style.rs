//! The reference colors measured in `docs/research/m6-reference-ui-tech.md` §3.2, enough to
//! judge the spike. The full "Trama One Dark" theme and the fonts come in #136.

use gpui::{Hsla, rgb};

pub const CONTENT_BACKGROUND: u32 = 0x0013_1519;
pub const TITLE_BAR_BACKGROUND: u32 = 0x0017_191d;
pub const BORDER: u32 = 0x0025_292f;
pub const ELEMENT_BACKGROUND: u32 = 0x0021_2329;
pub const CODE_BACKGROUND: u32 = 0x0022_2429;
pub const TEXT: u32 = 0x00de_e0e2;
pub const TEXT_MUTED: u32 = 0x00ad_b1b7;
pub const TEXT_PLACEHOLDER: u32 = 0x0087_8d96;
pub const ACCENT: u32 = 0x0073_ade8;
pub const SEND_ENABLED: u32 = 0x0072_a4ef;
pub const SEND_DISABLED: u32 = 0x009b_a2ab;

pub fn color(hex: u32) -> Hsla {
    rgb(hex).into()
}

/// User settings for the Zed crates: the reference colors over the base theme, the prose font
/// and an editor without the code-editor chrome.
pub const SETTINGS: &str = r##"{
  "ui_font_family": ".ZedSans",
  "ui_font_size": 16,
  "buffer_font_family": ".ZedMono",
  "buffer_font_size": 15,
  "cursor_blink": false,
  "current_line_highlight": "none",
  "show_wrap_guides": false,
  "scrollbar": { "show": "never" },
  "experimental.theme_overrides": {
    "background": "#131519ff",
    "editor.background": "#131519ff",
    "editor.foreground": "#dee0e2ff",
    "editor.active_line.background": "#13151900",
    "text": "#dee0e2ff",
    "text.muted": "#adb1b7ff",
    "text.placeholder": "#878d96ff",
    "text.accent": "#73ade8ff",
    "border": "#25292fff",
    "players": [
      { "cursor": "#73ade8ff", "background": "#73ade8ff", "selection": "#73ade83d" }
    ]
  }
}"##;
