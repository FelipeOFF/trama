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
