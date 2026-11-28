use super::*;

#[test]
fn a_reply_gives_the_name_of_its_json_object() {
    let text = |text: &str| {
        [ContentBlock::Text {
            text: text.to_owned(),
        }]
    };

    assert_eq!(
        parse(&text("Sure: {\"name\": \" Parser \"}")),
        Some("Parser".to_owned())
    );
    assert_eq!(parse(&text("{\"tags\": [\"Parser\"]}")), None);
    assert_eq!(parse(&text("{\"name\": \"  \"}")), None);
    assert_eq!(parse(&text("none")), None);
}
