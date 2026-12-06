use super::*;

#[test]
fn a_markdown_pass_is_current_only_for_the_text_line_and_selection_it_ran_on() {
    let mut pass = MarkdownPass::default();
    assert!(!pass.is_current("", 0, false));
    pass.record("# Title".to_owned(), 0, false);
    assert!(pass.is_current("# Title", 0, false));
    assert!(!pass.is_current("# Title!", 0, false));
    assert!(!pass.is_current("# Title", 1, false));
    assert!(!pass.is_current("# Title", 0, true));
    pass.invalidate();
    assert!(!pass.is_current("# Title", 0, false));
}

#[test]
fn a_card_goes_under_its_line_unless_the_start_of_the_line_is_folded() {
    let text = "**Bold:** one token\n\nnext line\n- item";
    let end = text.find(" token").unwrap() + " token".len();
    assert_eq!(card_place(text, end, &[]), (end..end, CardPlace::Below));
    let blank = text.find("\n\n").unwrap() + 1;
    assert_eq!(
        card_place(text, end, &[0..2, 6..8]),
        (blank..blank, CardPlace::Above)
    );
    let item = text.find("- item").unwrap();
    let last = text.len();
    let bullet = item..item + 2;
    assert_eq!(
        card_place(text, last, std::slice::from_ref(&bullet)),
        (last..last, CardPlace::Below),
        "no later line: the card stays under its own"
    );
}
