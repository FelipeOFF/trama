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

    assert_eq!(mentioned(&content), (vec![thread], true));
    assert_eq!(mentioned(&content[1..]), (Vec::new(), false));
}

#[test]
fn only_link_destinations_count_and_different_spellings_share_an_id() {
    let thread = ThreadId::new();
    let example = ThreadId::new();
    let mention = thread_mention(
        thread,
        &format!("Another thread:\n\n<trama://thread/{example}>"),
    );
    let uppercase = thread.to_string().to_uppercase();
    let content = vec![ContentBlock::Text {
        text: format!(
            "{mention} [Again](trama://thread/{uppercase}) trama://thread/{example}\n\n\
             [Not a UUID](trama://thread/invalid) [Suffix](trama://thread/{example}/extra)\n\n\
             `[Example](trama://thread/{example})` ([Trama]) (trama://docs)\n\n\
             ```md\n[Trama](trama://docs)\n```"
        ),
    }];

    assert_eq!(mentioned(&content), (vec![thread], false));
}
