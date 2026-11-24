//! O nome curto da thread nas pastas e na branch.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;

#[test]
fn the_slug_keeps_letters_and_digits_of_the_title_without_accents() {
    let thread = ThreadId::new();
    assert_eq!(
        slug(thread, Some("Refatora o Parser 2!")),
        "refatora-o-parser-2"
    );
    assert_eq!(slug(thread, Some("Ação rápida")), "acao-rapida");
    assert_eq!(slug(thread, Some("éíóúñ ç")), "eioun-c");
    let long = "a".repeat(60);
    assert_eq!(slug(thread, Some(&long)).len(), 40);
}

#[test]
fn without_a_title_the_slug_is_the_start_of_the_id() {
    let thread = ThreadId::new();
    let id = thread.to_string();
    assert_eq!(slug(thread, None), format!("thread-{}", &id[..8]));
    assert_eq!(slug(thread, Some(" !! ")), format!("thread-{}", &id[..8]));
}
