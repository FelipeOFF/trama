#![allow(clippy::unwrap_used)]

use super::*;

fn token(draft: &str) -> Token {
    token_at(draft, draft.len()).unwrap()
}

fn files(names: &[&str]) -> Vec<Item> {
    names
        .iter()
        .map(|name| Item::File((*name).to_owned()))
        .collect()
}

#[test]
fn a_word_opens_a_picker_and_leaving_every_word_closes_it() {
    let mut picker = PickerState::new();
    assert!(picker.open().is_none());
    assert!(picker.follow(token("@ma")));
    assert_eq!(picker.open().unwrap().token.query, "ma");
    picker.close();
    assert!(picker.open().is_none());
}

#[test]
fn a_new_query_of_the_same_word_drops_the_choice_and_keeps_the_skills() {
    let mut picker = PickerState::new();
    picker.follow(token("@a"));
    picker.load_skills(Task::ready(()));
    picker.set_skills(Vec::new());
    picker.step(&files(&["a", "b"]), 1);
    assert!(picker.open().unwrap().selected.is_some());
    assert!(picker.follow(token("@ab")));
    assert_eq!(picker.open().unwrap().token.query, "ab");
    assert!(picker.open().unwrap().selected.is_none());
    assert!(picker.skills().is_some());
    assert!(!picker.needs_skills());
}

#[test]
fn another_word_opens_a_new_picker_that_reads_the_skills_again() {
    let mut picker = PickerState::new();
    picker.follow(token("@a"));
    picker.load_skills(Task::ready(()));
    picker.set_skills(Vec::new());
    assert!(picker.follow(token("x /re")));
    assert_eq!(picker.open().unwrap().token.trigger, Trigger::Slash);
    assert!(picker.skills().is_none());
    assert!(picker.needs_skills());
}

#[test]
fn a_dismissed_picker_stays_closed_until_the_caret_leaves_its_word() {
    let mut picker = PickerState::new();
    assert!(!picker.dismiss());
    picker.follow(token("@a"));
    assert!(picker.dismiss());
    assert!(picker.open().is_none());
    assert!(!picker.follow(token("@ab")));
    assert!(picker.open().is_none());
    picker.close();
    assert!(picker.follow(token("@ab")));
    assert!(picker.open().is_some());
}

#[test]
fn the_files_count_only_for_the_query_they_were_searched_for() {
    let mut picker = PickerState::new();
    assert!(!picker.set_files("a".to_owned(), || vec!["lost".to_owned()]));
    assert_eq!(picker.files_to_search(), None);
    picker.follow(token("@a"));
    assert_eq!(picker.files_to_search().as_deref(), Some("a"));
    picker.search_files(Task::ready(()));
    assert_eq!(picker.files_to_search(), None);
    assert!(picker.files().is_empty());
    assert!(picker.set_files("a".to_owned(), || vec!["a.rs".to_owned()]));
    assert_eq!(picker.files(), ["a.rs".to_owned()]);
    picker.follow(token("@ab"));
    assert!(picker.files().is_empty());
    assert_eq!(picker.files_to_search().as_deref(), Some("ab"));
}

#[test]
fn a_slash_word_searches_no_files() {
    let mut picker = PickerState::new();
    picker.follow(token("/re"));
    assert_eq!(picker.files_to_search(), None);
}

#[test]
fn the_choice_moves_around_the_items_and_wraps() {
    let mut picker = PickerState::new();
    let items = files(&["a", "b", "c"]);
    assert!(!picker.step(&items, 1));
    picker.follow(token("@"));
    assert!(!picker.step(&[], 1));
    assert_eq!(picker.selection(items.clone()), Some(items[0].clone()));
    picker.step(&items, 1);
    assert_eq!(picker.selection(items.clone()), Some(items[1].clone()));
    picker.step(&items, -2);
    assert_eq!(picker.selection(items.clone()), Some(items[2].clone()));
    picker.step(&items, 1);
    assert_eq!(picker.selection(items.clone()), Some(items[0].clone()));
}

#[test]
fn confirming_closes_the_picker_on_its_word() {
    let mut picker = PickerState::new();
    assert_eq!(picker.confirm(), None);
    picker.follow(token("see @ma"));
    assert_eq!(picker.confirm(), Some(4..7));
    assert!(picker.open().is_none());
    assert!(!picker.follow(token("see @ma")));
}
