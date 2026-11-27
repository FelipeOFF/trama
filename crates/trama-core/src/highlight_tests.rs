use super::highlight_note;

#[test]
fn a_note_is_trimmed_and_a_blank_one_is_none() {
    assert_eq!(
        highlight_note(Some("  Check it.\n")),
        Some("Check it.".to_owned())
    );
    assert_eq!(highlight_note(Some(" \n\t")), None);
    assert_eq!(highlight_note(None), None);
}
