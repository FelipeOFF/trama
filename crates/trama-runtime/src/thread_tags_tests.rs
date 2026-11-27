use super::*;

#[test]
fn a_reply_gives_the_names_of_its_json_object() {
    let content = [ContentBlock::Text {
        text: "Sure: {\"tags\": [\"Parser\"]}".to_owned(),
    }];

    assert_eq!(parse(&content), Some(vec!["Parser".to_owned()]));
    assert_eq!(
        parse(&[ContentBlock::Text {
            text: "none".to_owned()
        }]),
        None
    );
}
