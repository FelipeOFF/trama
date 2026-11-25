//! The colors of the code blocks: the grammar's captures painted with the theme's syntax colors.

use gpui::{HighlightStyle, Hsla, rgb};
use syntax_theme::SyntaxTheme;
use trama_app::highlight::{highlights, knows};

fn keyword_color() -> Hsla {
    rgb(0x00c6_78dd).into()
}

fn theme() -> SyntaxTheme {
    SyntaxTheme::new([(
        "keyword".to_owned(),
        HighlightStyle {
            color: Some(keyword_color()),
            ..HighlightStyle::default()
        },
    )])
}

#[test]
fn a_known_language_paints_its_keywords_with_the_theme() {
    let code = "fn main() {}";

    let spans = highlights(code, "rust", &theme());

    assert!(
        spans
            .iter()
            .any(|(range, style)| *range == (0..2) && style.color == Some(keyword_color())),
        "{spans:?}"
    );
    assert!(knows("sh"));
    assert!(knows("Python"));
    assert!(knows("json"));
}

#[test]
fn an_unknown_language_stays_plain() {
    assert!(!knows("cobol"));
    assert!(highlights("PERFORM X.", "cobol", &theme()).is_empty());
}
