use trama_app::markdown::{
    Decoration, FileLink, RenderedCode, RenderedHeading, RenderedMath, RenderedTable,
    checkout_file_url, checkout_link, decorations, preview, preview_document, preview_outside,
    preview_sections, web_link_at, worktree_link,
};

#[test]
fn a_relative_transcript_link_resolves_to_a_file_inside_the_checkout() -> std::io::Result<()> {
    let folder = tempfile::tempdir()?;
    let checkout = folder.path().join("project");
    std::fs::create_dir(&checkout)?;
    let file = checkout.join("build notes.md");
    std::fs::write(&file, "notes")?;
    let outside = folder.path().join("outside.md");
    std::fs::write(&outside, "outside")?;
    std::os::unix::fs::symlink(outside, checkout.join("symlink.md"))?;

    assert_eq!(
        checkout_file_url(&checkout, "./build%20notes.md#L2")
            .and_then(|url| url.to_file_path().ok()),
        Some(file.canonicalize()?),
    );
    for link in [
        "../outside.md",
        "symlink.md",
        "missing.md",
        "file:///etc/passwd",
        "https://example.invalid",
    ] {
        assert!(checkout_file_url(&checkout, link).is_none());
    }
    Ok(())
}

#[test]
fn a_file_link_names_the_file_and_the_row_of_its_anchor_without_the_disk() {
    let checkout = std::path::Path::new("/nonexistent/project");
    let link = |path: &str, row| {
        Some(FileLink {
            path: path.into(),
            row,
        })
    };

    assert_eq!(
        checkout_link(checkout, "docs/a%20b.md#L42"),
        link("docs/a b.md", Some(41))
    );
    assert_eq!(checkout_link(checkout, "./gone.md"), link("gone.md", None));
    assert_eq!(checkout_link(checkout, "x.rs#L0"), link("x.rs", Some(0)));
    assert_eq!(checkout_link(checkout, "x.rs#top"), link("x.rs", None));
    for outside in [
        "../outside.md",
        ".",
        "https://example.invalid",
        "/etc/passwd",
    ] {
        assert_eq!(checkout_link(checkout, outside), None, "{outside}");
    }

    assert_eq!(
        worktree_link("worktree://c1/src/main%20file.rs#L42C7"),
        Some(("c1", link("src/main file.rs", Some(41)).unwrap()))
    );
    assert_eq!(
        worktree_link("worktree://c1/a.rs#L3-L9"),
        Some(("c1", link("a.rs", Some(2)).unwrap()))
    );
    assert_eq!(
        worktree_link("worktree://c1/a.rs"),
        Some(("c1", link("a.rs", None).unwrap()))
    );
    for invalid in [
        "worktree://c1",
        "worktree:///a.rs",
        "worktree://c1/",
        "worktree://c1/a%ZZ.rs",
        "worktree://c1/a%2",
        "worktree://c1/%FF.rs",
        "file:///a.rs",
    ] {
        assert_eq!(worktree_link(invalid), None, "{invalid}");
    }
}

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

#[test]
fn a_link_hides_its_brackets_and_url_and_keeps_its_text() {
    let text = "see [the docs](https://example.com) now";

    assert_eq!(
        decorations(text),
        vec![Decoration::Link {
            span: 4..35,
            text: 5..13,
            url: 15..34,
        }]
    );
    let plan = preview(&format!("{text}\nnext"), text.len() + 2);
    assert_eq!(plan.links, vec![5..13]);
    assert_eq!(plan.hidden, vec![4..5, 13..35]);
}

#[test]
fn a_fenced_code_block_takes_its_lines_and_its_language_and_hides_the_markdown_inside() {
    let text = "intro\n```rust\nlet a = *b*;\n```\nafter **x**";

    assert_eq!(
        decorations(text),
        vec![
            Decoration::CodeBlock {
                lines: 6..30,
                language: "rust".to_owned(),
                code: 14..26,
            },
            Decoration::Strong {
                span: 37..42,
                content: 39..40,
            },
        ]
    );
}

#[test]
fn a_fence_that_never_closes_runs_to_the_end() {
    let text = "```\nstill typing";

    assert_eq!(
        decorations(text),
        vec![Decoration::CodeBlock {
            lines: 0..16,
            language: String::new(),
            code: 4..16,
        }]
    );
}

#[test]
fn a_table_reads_its_cells_without_the_separator() {
    let text = "| File | Lines |\n|---|:-:|\n| a.rs | 1 |\nafter";

    assert_eq!(
        decorations(text),
        vec![Decoration::Table {
            lines: 0..39,
            rows: vec![
                vec!["File".to_owned(), "Lines".to_owned()],
                vec!["a.rs".to_owned(), "1".to_owned()],
            ],
        }]
    );
    assert!(decorations("| not | a table |\nplain").is_empty());
}

#[test]
fn a_block_with_the_caret_inside_shows_its_source() {
    let text = "```sh\nls\n```\n| a |\n|---|\n| 1 |\nend";

    let away = preview(text, text.len());
    assert_eq!(
        away.code_blocks,
        vec![RenderedCode {
            lines: 0..12,
            language: "sh".to_owned(),
            code: 6..8,
        }]
    );
    assert_eq!(
        away.tables,
        vec![RenderedTable {
            lines: 13..30,
            rows: vec![vec!["a".to_owned()], vec!["1".to_owned()]],
        }]
    );

    let inside = preview(text, 7);
    assert!(inside.code_blocks.is_empty());
    assert_eq!(inside.code, vec![6..8]);
    assert_eq!(inside.tables.len(), 1);
}

#[test]
fn markdown_inside_an_opaque_range_is_left_alone() {
    let text = "**a** and `b`";

    let plan = preview_outside(text, text.len() + 1, std::slice::from_ref(&(0..5)));

    assert!(plan.strong.is_empty());
    assert_eq!(plan.code, vec![11..12]);
}

#[test]
fn an_unclosed_fence_in_history_cannot_consume_the_draft() {
    let history = "```rust\nlet x = 1;";
    let text = format!("{history}\n\n## Draft\nediting here");
    let draft = history.len() + 2;

    let plan = preview_sections(&text, text.len(), [0..history.len(), draft..text.len()]);

    assert_eq!(plan.code_blocks[0].lines, 0..history.len());
    assert_eq!(plan.headings[0].line, draft..draft + "## Draft".len());
}

#[test]
fn opening_a_markdown_link_resolves_its_web_address_at_the_caret() {
    let text = "See [the docs](https://example.com/docs)";
    assert_eq!(web_link_at(text, 6), Some("https://example.com/docs"));
    assert_eq!(web_link_at(text, 1), None);
    assert_eq!(web_link_at("[local](notes.md)", 2), None);
}

#[test]
fn an_attachment_line_becomes_one_chip_with_its_label_and_a_link_stays_a_link() {
    let text = "see\n[pasted-text.txt · 3 lines](attachment://paste-1)\n[docs](https://x.y)";

    assert_eq!(
        decorations(text)[0],
        Decoration::Attachment {
            line: 4..54,
            label: 5..31,
        }
    );
    let plan = preview(text, 0);
    assert_eq!(plan.attachments, vec![(4..54, 5..31)]);
    assert_eq!(plan.links.len(), 1);
}

#[test]
fn a_display_formula_between_dollar_lines_takes_its_lines_and_its_latex() {
    let text = "intro\n$$\n\\frac{a}{b}\n$$\nafter";

    assert_eq!(
        decorations(text),
        vec![Decoration::Math {
            lines: 6..23,
            formula: 9..20,
        }]
    );
}

#[test]
fn a_one_line_formula_and_a_bracket_formula_are_formulas_too() {
    let text = "$$ x^2 $$\n\\[\ny\n\\]";

    assert_eq!(
        decorations(text),
        vec![
            Decoration::Math {
                lines: 0..9,
                formula: 3..6,
            },
            Decoration::Math {
                lines: 10..17,
                formula: 13..14,
            },
        ]
    );
}

#[test]
fn an_unclosed_formula_and_inline_dollars_stay_text() {
    assert!(decorations("$$\nstill typing").is_empty());
    assert!(decorations("costs $5 or $6").is_empty());
}

#[test]
fn code_fences_close_only_with_a_matching_marker_and_at_least_the_opening_width() {
    let text = "  ````mermaid\nflowchart LR\n```\n~~~~~\n  `````\nafter";
    let plan = preview(text, text.len());
    assert_eq!(plan.code_blocks.len(), 1);
    let code = &plan.code_blocks[0];
    assert_eq!(code.language, "mermaid");
    assert_eq!(&text[code.code.clone()], "flowchart LR\n```\n~~~~~");
    assert!(decorations("    ~~~mermaid").is_empty());
    let invalid = "```mer`maid\nafter";
    assert!(preview(invalid, invalid.len()).code_blocks.is_empty());
}

#[test]
fn a_formula_away_from_the_caret_is_rendered_and_under_it_shows_its_source() {
    let text = "$$\nx\n$$\nend";

    assert_eq!(
        preview(text, text.len()).formulas,
        vec![RenderedMath {
            lines: 0..7,
            formula: 3..4,
        }]
    );
    assert!(preview(text, 3).formulas.is_empty());
}

#[test]
fn a_diagram_above_the_draft_stays_drawn_with_the_caret_on_it_and_one_in_the_draft_shows_code() {
    let history = "```mermaid\nflowchart LR\n  A --> B\n```";
    let text = format!("{history}\n\n```mermaid\nflowchart LR\n  C --> D\n```");
    let draft = history.len() + 2;
    let sections = [0..history.len(), draft..text.len()];

    let on_history = preview_document(&text, 0, sections.clone(), draft..text.len());
    assert_eq!(on_history.code_blocks.len(), 2);
    assert_eq!(on_history.code_blocks[0].lines, 0..history.len());
    assert!(on_history.code.is_empty());

    let on_draft = preview_document(&text, text.len(), sections, draft..text.len());
    assert_eq!(on_draft.code_blocks.len(), 1);
    assert_eq!(on_draft.code_blocks[0].lines, 0..history.len());
    assert_eq!(on_draft.code.len(), 1);
}

#[test]
fn a_list_item_is_a_dash_or_a_numbered_line_inside_any_quote_and_indentation() {
    for item in [
        "- one",
        "  - nested",
        "> - quoted",
        "1. first",
        "12. twelfth",
        "-",
        "\t- tab",
    ] {
        assert!(
            trama_app::markdown::is_list_item(item),
            "{item:?} is an item"
        );
    }
    for other in ["plain", "-dash", "1.5 apples", "* star", "#. no", ""] {
        assert!(
            !trama_app::markdown::is_list_item(other),
            "{other:?} is not"
        );
    }
}

#[test]
fn return_continues_a_list_or_a_quote_and_an_empty_item_ends_the_list() {
    use trama_app::markdown::{Continuation, list_continuation};
    let enter = |line: &str| list_continuation(line, line.len());
    let prefix = |text: &str| Continuation::Prefix(text.to_owned());
    assert_eq!(enter("- one"), prefix("- "));
    assert_eq!(enter("  + nested"), prefix("  + "));
    assert_eq!(enter("9. ninth"), prefix("10. "));
    assert_eq!(enter("* star"), prefix("* "));
    assert_eq!(enter("\t- tab"), prefix("\t- "));
    assert_eq!(enter("- [x] done"), prefix("- [ ] "));
    assert_eq!(enter("- [ ] "), Continuation::End { marker: 0..6 });
    assert_eq!(enter("  > > 9. [x] done"), prefix("  > > 10. [ ] "));
    assert_eq!(enter("> - "), Continuation::End { marker: 2..4 });
    assert_eq!(enter("> said"), prefix("> "));
    assert_eq!(enter(">"), prefix("> "));
    assert_eq!(enter(">> deeper"), prefix(">> "));
    assert_eq!(enter("- "), Continuation::End { marker: 0..2 });
    assert_eq!(enter("  3. "), Continuation::End { marker: 0..5 });
    assert_eq!(enter("plain"), Continuation::None);
    assert_eq!(enter("-dash"), Continuation::None);
    assert_eq!(enter("-é"), Continuation::None);
    assert_eq!(enter("-"), Continuation::None);
    assert_eq!(enter("18446744073709551616. item"), Continuation::None);
}
