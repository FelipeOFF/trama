//! The search of the menu of "Add Project to Thread", without the window.

use super::matches_query;

#[test]
fn a_name_matches_the_letters_of_the_query_in_order_whatever_the_case() {
    assert!(matches_query("web-app", ""));
    assert!(matches_query("web-app", "web"));
    assert!(matches_query("web-app", "WA"));
    assert!(matches_query("billing-api", "bill api"));
    assert!(matches_query("Ação", "aç"));
}

#[test]
fn a_name_without_the_letters_in_order_does_not_match() {
    assert!(!matches_query("web-app", "zzz"));
    assert!(!matches_query("web-app", "pw"));
    assert!(!matches_query("api", "apis"));
}
