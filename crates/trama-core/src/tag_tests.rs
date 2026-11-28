use super::*;

#[test]
fn a_color_reads_back_from_its_stored_name_or_its_label() {
    for color in TagColor::ALL {
        assert_eq!(TagColor::parse(color.as_str()), Some(color));
        assert_eq!(TagColor::parse(color.label()), Some(color));
    }
    assert_eq!(TagColor::parse("teal"), None);
}
