// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;

#[test]
fn a_text_that_fits_one_page_stays_whole() {
    let full = "a".repeat(PAGE_SIZE);

    assert_eq!(split("um\ndois\n"), ["um\ndois\n"]);
    assert_eq!(split(&full), [full]);
}

#[test]
fn pages_end_at_the_last_line_that_fits() {
    let line = format!("{}\n", "a".repeat(99));
    let text = line.repeat(400);

    let pages = split(&text);

    assert_eq!(pages.len(), 3);
    assert_eq!(pages[0], line.repeat(163));
    assert_eq!(pages[1], line.repeat(163));
    assert_eq!(pages[2], line.repeat(74));
}

#[test]
fn a_line_longer_than_a_page_is_cut_where_the_page_ends() {
    let text = format!("{}\nfim\n", "a".repeat(PAGE_SIZE + 10));

    let pages = split(&text);

    assert_eq!(pages, ["a".repeat(PAGE_SIZE), "a".repeat(10) + "\nfim\n"]);
}

#[test]
fn a_line_end_in_the_first_half_of_the_page_does_not_shorten_it() {
    let short = format!("{}\n", "a".repeat(PAGE_SIZE / 2 - 2));
    let at_half = format!("{}\n", "b".repeat(PAGE_SIZE / 2 - 1));
    let rest = "c".repeat(PAGE_SIZE);

    let early = split(&(short.clone() + &rest));
    let half = split(&(at_half.clone() + &rest));

    assert_eq!(early[0].len(), PAGE_SIZE);
    assert!(early[0].starts_with(&short));
    assert_eq!(half[0], at_half);
}

#[test]
fn a_page_never_ends_inside_a_character() {
    let text = "a".repeat(PAGE_SIZE - 1) + "é" + "fim";

    let pages = split(&text);

    assert_eq!(pages, ["a".repeat(PAGE_SIZE - 1), "éfim".to_owned()]);
}

#[test]
fn a_note_goes_after_a_blank_line() {
    assert_eq!(noted("um\n", "nota"), "um\n\n[nota]");
    assert_eq!(noted("um", "nota"), "um\n\n[nota]");
}
