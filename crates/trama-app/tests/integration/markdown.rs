use trama_app::markdown::{Decoration, RenderedHeading, decorations, preview};

#[test]
fn a_heading_line_keeps_its_marker_and_text_apart() {
    let text = "intro\n## look at the headings\nbody";

    assert_eq!(
        decorations(text),
        vec![Decoration::Heading {
            line: 6..29,
            marker: 6..9,
            level: 2,
        }]
    );
}

#[test]
fn bold_italic_and_code_spans_hide_only_their_markers() {
    let text = "It takes **markdown**, *italic* and `code`";

    assert_eq!(
        decorations(text),
        vec![
            Decoration::Strong {
                span: 9..21,
                content: 11..19,
            },
            Decoration::Emphasis {
                span: 23..31,
                content: 24..30,
            },
            Decoration::Code {
                span: 36..42,
                content: 37..41,
            },
        ]
    );
}

#[test]
fn a_list_item_marks_its_bullet_and_parses_the_rest_of_the_line() {
    let text = "- one **two**\n* three";

    assert_eq!(
        decorations(text),
        vec![
            Decoration::Bullet { marker: 0..2 },
            Decoration::Strong {
                span: 6..13,
                content: 8..11,
            },
            Decoration::Bullet { marker: 14..16 },
        ]
    );
}

#[test]
fn an_image_line_becomes_one_image_with_its_alt_text() {
    let text = "before\n![image](paste-1)\nafter";

    assert_eq!(
        decorations(text),
        vec![Decoration::Image {
            line: 7..24,
            alt: 9..14,
            source: 16..23,
        }]
    );
}

#[test]
fn unclosed_markers_and_plain_hashes_stay_plain_text() {
    let text = "a **b and `c\n#no space\n![x](y) trailing";

    assert_eq!(decorations(text), Vec::new());
}

#[test]
fn offsets_are_bytes_so_accented_text_keeps_its_ranges() {
    let text = "é **ç**";

    assert_eq!(
        decorations(text),
        vec![Decoration::Strong {
            span: 3..9,
            content: 5..7,
        }]
    );
}

#[test]
fn the_preview_renders_every_line_but_the_one_under_the_caret() {
    let text = "## Title\nsome **bold** and `code`\n- item\n![image](a)\nend";
    let caret = text.len();

    let plan = preview(text, caret);

    assert_eq!(plan.caret_line, 53);
    assert_eq!(
        plan.headings,
        vec![RenderedHeading {
            line: 0..8,
            text: 3..8,
            level: 2,
        }]
    );
    assert!(plan.raw_headings.is_empty());
    assert_eq!(plan.strong, vec![16..20]);
    assert_eq!(plan.code, vec![28..32]);
    assert_eq!(plan.hidden, vec![14..16, 20..22, 27..28, 32..33]);
    assert_eq!(plan.bullets, vec![34..36]);
    assert_eq!(plan.images, vec![41..52]);
}

#[test]
fn the_line_under_the_caret_keeps_its_markers_and_a_raw_bold_heading() {
    let text = "## Title\n- *it*";

    let on_heading = preview(text, 4);
    assert!(on_heading.headings.is_empty());
    assert_eq!(on_heading.raw_headings, vec![0..8]);
    assert_eq!(on_heading.bullets, vec![9..11]);
    assert_eq!(on_heading.hidden, vec![11..12, 14..15]);

    let on_item = preview(text, text.len());
    assert_eq!(on_item.caret_line, 9);
    assert!(on_item.bullets.is_empty());
    assert!(on_item.hidden.is_empty());
    assert_eq!(on_item.emphasis, vec![12..14]);
}
