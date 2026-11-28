//! The search of the menu of "Add Project to Thread", without the window.

use crate::search_menu::search_rank;

#[test]
fn a_name_matches_the_letters_of_the_query_in_order_whatever_the_case() {
    assert!(search_rank("", "web-app").is_some());
    assert!(search_rank("web", "web-app").is_some());
    assert!(search_rank("WA", "web-app").is_some());
    assert!(search_rank("aç", "Ação").is_some());
}

#[test]
fn a_name_without_the_letters_in_order_does_not_match() {
    assert!(search_rank("zzz", "web-app").is_none());
    assert!(search_rank("pw", "web-app").is_none());
    assert!(search_rank("apis", "api").is_none());
}
