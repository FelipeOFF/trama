#![allow(clippy::unwrap_used)]

use super::*;

#[test]
fn a_word_that_starts_with_an_at_sign_opens_the_mentions() {
    let token = token_at("Read @gui now", 9).unwrap();
    assert_eq!(token.trigger, Trigger::Mention);
    assert_eq!(token.range, 5..9);
    assert_eq!(token.query, "gui");
    assert_eq!(token_at("a@b", 3), None);
    assert_eq!(token_at("@", 1).unwrap().query, "");
}

#[test]
fn a_slash_word_without_another_slash_opens_the_commands() {
    assert_eq!(token_at("/rev", 4).unwrap().trigger, Trigger::Slash);
    assert_eq!(token_at("see /usr/bin", 12), None);
    assert_eq!(token_at("text ", 5), None);
}

#[test]
fn the_caret_must_follow_a_prefix_and_can_be_next_to_unicode() {
    assert_eq!(token_at("text", 0), None);
    assert_eq!(token_at("text @file", 5), None);
    assert_eq!(token_at("é", 2), None);
    assert_eq!(token_at("@é", 2), None);
    assert_eq!(token_at("@é", 3).unwrap().query, "é");
}

#[test]
fn the_selected_terminal_stays_selected_when_files_arrive() {
    let mut picker = Picker::new(token_at("@", 1).unwrap());
    picker.selected = Some(Item::NewTerminal);
    let options = items(&picker.token, &["guide.md".to_owned()], &[], &[]);
    assert_eq!(picker.selected_index(&options), Some(1));
}
