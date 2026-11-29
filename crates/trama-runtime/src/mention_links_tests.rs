use super::*;

#[test]
fn the_links_give_the_threads_once_and_whether_the_documentation_is_mentioned() {
    let thread = ThreadId::new();
    let content = vec![
        ContentBlock::Text {
            text: format!(
                "{} {} trama://thread/abc {}",
                thread_mention(thread, "One"),
                thread_mention(thread, "Two"),
                documentation_mention()
            ),
        },
        ContentBlock::Text {
            text: "trama://docs without a link".to_owned(),
        },
    ];

    assert_eq!(mentioned(&content), (vec![thread.to_string()], true));
    assert_eq!(mentioned(&content[1..]), (Vec::new(), false));
}
