// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

const TEXT: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\neight\nnine\n";

fn numbers(excerpt: &FileExcerpt) -> Vec<u32> {
    excerpt.lines.iter().map(|line| line.number).collect()
}

#[test]
fn a_selection_in_a_line_takes_its_one_based_ends_and_only_its_line() {
    let start = TEXT.find("four").unwrap() + 1;
    let (excerpt, quote) = FileExcerpt::of_file("/work", "notes.txt", TEXT, start..start + 2);

    assert_eq!(quote, "ou");
    assert_eq!(excerpt.path, "notes.txt");
    assert_eq!(excerpt.start, TextPoint::new(4, 2));
    assert_eq!(excerpt.end, TextPoint::new(4, 4));
    assert_eq!(numbers(&excerpt), vec![4]);
    assert_eq!(excerpt.lines[0].text, "four");
    assert_eq!(excerpt.lines[0].prefix, None);
}

#[test]
fn a_selection_that_ends_at_a_line_start_holds_none_of_that_line() {
    let start = TEXT.find("seven").unwrap();
    let end = TEXT.find("nine").unwrap();
    let (excerpt, quote) = FileExcerpt::of_file("/work", "notes.txt", TEXT, start..end);

    assert_eq!(quote, "seven\neight\n");
    assert_eq!(excerpt.start, TextPoint::new(7, 1));
    assert_eq!(excerpt.end, TextPoint::new(9, 1));
    assert_eq!(numbers(&excerpt), vec![7, 8]);
    assert_eq!(excerpt.selected_numbers(), vec![7, 8]);
}

#[test]
fn the_context_numbers_each_line_and_quotes_the_selection_in_each_line() {
    let start = TEXT.find("hree").unwrap();
    let end = TEXT.find("four").unwrap() + 2;
    let (excerpt, _) = FileExcerpt::of_file("/work", "notes.txt", TEXT, start..end);

    assert_eq!(
        excerpt.model_context(),
        "Captured selection: 3:2 to 4:3 (end exclusive; 1-based lines and UTF-8 byte columns).\n\
         \x20    3 t<quote>hree</quote>\n\
         \x20    4 <quote>fo</quote>ur"
    );
}

#[test]
fn a_diff_excerpt_has_its_prefixes_and_no_captured_columns() {
    let excerpt = FileExcerpt {
        root: "/work".to_owned(),
        path: "src/main.rs".to_owned(),
        diff: Some("last_commit".to_owned()),
        start: TextPoint::new(12, 1),
        end: TextPoint::new(12, 15),
        lines: vec![
            ExcerptLine {
                number: 12,
                prefix: Some('-'),
                text: "    kept(); <".to_owned(),
                selected: true,
                model_selection: None,
            },
            ExcerptLine {
                number: 12,
                prefix: Some('+'),
                text: "    changed();".to_owned(),
                selected: true,
                model_selection: None,
            },
        ],
    };

    assert_eq!(
        excerpt.model_context(),
        "-   12 <quote>    kept(); &lt;</quote>\n+   12 <quote>    changed();</quote>"
    );
}

#[test]
fn a_selection_longer_than_the_window_leaves_its_middle_out() {
    let mut text = String::new();
    for at in 1..=400 {
        let _ = writeln!(text, "line number {at:03}");
    }
    let (excerpt, _) = FileExcerpt::of_file("/work", "long.txt", &text, 0..text.len() - 1);

    let context = excerpt.model_context();

    assert!(context.len() < 4096 + 200, "{}", context.len());
    assert!(
        context.contains("<quote>line number 001</quote>"),
        "{context}"
    );
    assert!(
        context.contains("<quote>line number 400</quote>"),
        "{context}"
    );
    assert!(context.contains("<omitted bytes=\""), "{context}");
}

#[test]
fn a_short_selection_in_a_large_line_stays_in_the_model_context() {
    let text = format!("{} verify() {}", "é".repeat(3000), "x".repeat(6000));
    let at = text.find("verify()").unwrap();
    let (excerpt, _) = FileExcerpt::of_file("/work", "large.txt", &text, at..at + 8);

    let sent = excerpt.model_context();

    assert!(sent.contains("<quote>verify()</quote>"), "{sent}");
    assert!(sent.contains("<omitted-context bytes=\""), "{sent}");
    assert!(sent.len() < CONTEXT_WINDOW, "{}", sent.len());
}

#[test]
fn without_a_selection_the_target_is_the_paragraph_of_the_caret() {
    let text = "fn a() {}\n\nfn main() {\n    run();\n}\n\nfn b() {}\n";
    let caret = text.find("run").unwrap();

    let paragraph = paragraph_at(text, caret);

    assert_eq!(&text[paragraph], "fn main() {\n    run();\n}");
    let blank = text.find("\n\n").unwrap() + 1;
    assert_eq!(paragraph_at(text, blank), blank..blank);
}
