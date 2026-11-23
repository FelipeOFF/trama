//! O formato do patch: o que ele aceita, o que recusa e como os trechos acham o lugar deles.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::{Chunk, Kind, Section, added, apply, parse};

fn update(chunks: &str) -> Vec<Chunk> {
    let patch = format!("*** Begin Patch\n*** Update File: a.txt\n{chunks}*** End Patch");
    match parse(&patch).unwrap().remove(0) {
        Section::Update { chunks, .. } => chunks,
        other => panic!("não é uma atualização: {other:?}"),
    }
}

fn refused(patch: &str) -> String {
    parse(patch).unwrap_err()
}

#[test]
fn a_patch_needs_the_envelope_and_at_least_one_section() {
    assert!(refused("*** Add File: a\n+a\n*** End Patch").contains("Begin Patch"));
    assert!(refused("*** Begin Patch\n*** Add File: a\n+a").contains("End Patch"));
    assert!(refused("*** Begin Patch\n*** End Patch").contains("no file sections"));
}

#[test]
fn each_section_has_a_known_header_and_well_formed_lines() {
    let begin = "*** Begin Patch\n";
    let end = "*** End Patch";
    assert!(refused(&format!("{begin}*** Rename File: a\n{end}")).contains("not a file section"));
    assert!(refused(&format!("{begin}*** Add File: a\nsem mais\n{end}")).contains("`+`"));
    assert!(refused(&format!("{begin}*** Update File: a\n{end}")).contains("no changes"));
    assert!(
        refused(&format!("{begin}*** Update File: a\n@@\n*linha\n{end}"))
            .contains("not a change line")
    );
}

#[test]
fn the_sections_keep_their_paths_lines_and_moves() {
    let sections = parse(
        "*** Begin Patch\n*** Add File: novo.txt\n+um\n+\n*** Delete File: velho.txt\n\
         *** Update File: a.txt\n*** Move to: b.txt\n*** End Patch\n",
    )
    .unwrap();

    assert_eq!(
        sections,
        [
            Section::Add {
                path: "novo.txt".to_owned(),
                lines: vec!["um".to_owned(), String::new()],
            },
            Section::Delete {
                path: "velho.txt".to_owned(),
            },
            Section::Update {
                path: "a.txt".to_owned(),
                to: Some("b.txt".to_owned()),
                chunks: Vec::new(),
            },
        ]
    );
    assert_eq!(sections[1].path(), "velho.txt");
    assert_eq!(added(&["um".to_owned(), String::new()]), "um\n\n");
}

#[test]
fn a_chunk_without_a_header_and_an_empty_line_count_as_context() {
    let chunks = update(" a\n\n-b\n+c\n");

    assert_eq!(
        chunks,
        [Chunk {
            anchor: None,
            old: vec!["a".to_owned(), String::new(), "b".to_owned()],
            new: vec!["a".to_owned(), String::new(), "c".to_owned()],
            at_end: false,
            kinds: vec![Kind::Context, Kind::Context, Kind::Removed, Kind::Added],
        }]
    );
    assert_eq!(apply("a.txt", "a\n\nb\n", &chunks).unwrap(), "a\n\nc\n");
}

#[test]
fn a_context_line_that_maps_differently_on_each_side_leaves_and_comes_back() {
    let chunks = update(" a\n-b\n+c\n");

    let mapped = chunks[0]
        .mapped::<()>(
            |line| Ok(line.replace('a', "antigo")),
            |line| Ok(line.replace('a', "novo")),
        )
        .unwrap();

    assert_eq!(mapped.old, ["antigo", "b"]);
    assert_eq!(mapped.new, ["novo", "c"]);
    assert_eq!(
        mapped.kinds,
        [Kind::Removed, Kind::Added, Kind::Removed, Kind::Added]
    );
}

#[test]
fn a_chunk_that_ends_the_file_only_matches_at_the_end() {
    let chunks = update("@@\n x\n+fim\n*** End of File\n");

    assert_eq!(
        apply("a.txt", "x\ny\nx\n", &chunks).unwrap(),
        "x\ny\nx\nfim\n"
    );
}

#[test]
fn a_chunk_that_only_adds_goes_after_its_anchor_or_at_the_end() {
    let after_anchor = update("@@ fn a() {\n+    novo();\n");
    let at_end = update("@@\n+fim\n");

    assert_eq!(
        apply("a.txt", "fn a() {\n}\n", &after_anchor).unwrap(),
        "fn a() {\n    novo();\n}\n"
    );
    assert_eq!(apply("a.txt", "a\n", &at_end).unwrap(), "a\nfim\n");
    assert_eq!(apply("a.txt", "", &at_end).unwrap(), "fim\n");
}

#[test]
fn the_lines_match_without_trailing_spaces_when_they_do_not_match_exactly() {
    let chunks = update("@@\n-a\n+b\n");

    assert_eq!(apply("a.txt", "a   \nz\n", &chunks).unwrap(), "b\nz\n");
}

#[test]
fn the_file_keeps_its_line_breaks_and_its_missing_last_break() {
    let chunks = update("@@\n-a\n+b\n");

    assert_eq!(apply("a.txt", "a\r\nz\r\n", &chunks).unwrap(), "b\r\nz\r\n");
    assert_eq!(apply("a.txt", "z\na", &chunks).unwrap(), "z\nb");
}

#[test]
fn stale_and_ambiguous_chunks_are_refused() {
    let missing_anchor = update("@@ fn nada() {\n-a\n+b\n");
    let missing_lines = update("@@\n-c\n+d\n");
    let twice = update("@@\n-a\n+b\n");

    let anchor = apply("a.txt", "a\n", &missing_anchor).unwrap_err();
    let lines = apply("a.txt", "a\n", &missing_lines).unwrap_err();
    let ambiguous = apply("a.txt", "a\na\n", &twice).unwrap_err();
    let past_the_end = apply("a.txt", "", &missing_lines).unwrap_err();

    assert!(anchor.starts_with("Stale content"), "{anchor}");
    assert!(anchor.contains("@@ fn nada() {"), "{anchor}");
    assert!(lines.starts_with("Stale content"), "{lines}");
    assert!(ambiguous.contains("matches 2 places"), "{ambiguous}");
    assert!(past_the_end.starts_with("Stale content"), "{past_the_end}");
}

#[test]
fn later_chunks_only_match_after_the_earlier_ones() {
    let chunks = update("@@\n-y\n+1\n@@\n-x\n+2\n");

    assert_eq!(apply("a.txt", "x\ny\nx\n", &chunks).unwrap(), "x\n1\n2\n");
}
