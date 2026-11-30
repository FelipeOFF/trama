//! The search of the composer's Vim mode, without the editor.

use super::find_match;

#[test]
fn a_match_after_the_offset_wins_forward_and_one_before_it_backward() {
    let text = "abc xyz abc";
    assert_eq!(find_match(text, "abc", 0, false), Some(8));
    assert_eq!(find_match(text, "abc", 8, true), Some(0));
    assert_eq!(find_match(text, "xyz", 0, false), Some(4));
}

#[test]
fn the_search_wraps_past_the_ends_and_ignores_case() {
    let text = "abc xyz abc";
    assert_eq!(find_match(text, "ABC", 8, false), Some(0));
    assert_eq!(find_match(text, "abc", 0, true), Some(8));
    assert_eq!(find_match(text, "Ação", 0, false), None);
    assert_eq!(find_match("uma ação", "AÇÃO", 0, false), Some(4));
}

#[test]
fn an_empty_query_or_one_missing_from_the_text_matches_nothing() {
    assert_eq!(find_match("abc", "", 0, false), None);
    assert_eq!(find_match("abc", "zzz", 0, true), None);
}
