// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::*;
use crate::{Message, MessageId, Role, ThreadId, Timestamp, TurnId};

fn group(quote: &str, text: &str) -> CommentGroup {
    CommentGroup {
        id: Some(CommentId::new()),
        message: MessageId::new(),
        offset: 0,
        before: String::new(),
        quote: quote.to_owned(),
        after: String::new(),
        comments: vec![CommentEntry::new("Felipe", text)],
        file: None,
    }
}

fn message(role: Role, content: Vec<ContentBlock>) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: ThreadId::new(),
        turn_id: TurnId::new(),
        seq: 0,
        role,
        content,
        created_at: Timestamp::from_millis(0),
    }
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

#[test]
fn a_comment_reaches_the_model_as_a_comments_group_with_its_quote_in_context() {
    let comments = Comments {
        groups: vec![CommentGroup {
            before: "Say ".to_owned(),
            after: " there.".to_owned(),
            ..group("Hello", "What does this mean?")
        }],
    };

    assert_eq!(
        comments.as_model_text(),
        "<comments>\n  <context>Say <quote>Hello</quote> there.</context>\n  \
         <comment from=\"Felipe\">What does this mean?</comment>\n</comments>"
    );
}

#[test]
fn the_model_text_escapes_markup_in_the_quote_and_the_comment() {
    let comments = Comments {
        groups: vec![group("a < b && c", "Why <not> \"x\"?")],
    };

    let text = comments.as_model_text();

    assert!(
        text.contains("<quote>a &lt; b &amp;&amp; c</quote>"),
        "{text}"
    );
    assert!(
        text.contains("<comment from=\"Felipe\">Why &lt;not&gt; \"x\"?</comment>"),
        "{text}"
    );
}

#[test]
fn each_group_is_its_own_comments_element_with_its_chain_in_order() {
    let mut first = group("one", "First?");
    first.comments.push(CommentEntry::new(AGENT_AUTHOR, "Yes."));
    first.comments.push(CommentEntry::new("Felipe", "Sure?"));
    let comments = Comments {
        groups: vec![first, group("two", "Second?")],
    };

    let text = comments.as_model_text();

    assert_eq!(text.matches("<comments>").count(), 2, "{text}");
    let first = text.find("First?").unwrap();
    let reply = text.find("from=\"agent\">Yes.").unwrap();
    let again = text.find("Sure?").unwrap();
    assert!(first < reply && reply < again, "{text}");
}

#[test]
fn the_context_around_a_quote_stays_in_its_paragraph() {
    let text = "Intro.\n\nThe cat sat on the mat today.\n\nOutro.";
    let start = text.find("sat").unwrap();

    let (before, after) = surrounding(text, start..start + "sat on".len());

    assert_eq!(before, "The cat ");
    assert_eq!(after, " the mat today.");
}

#[test]
fn a_long_context_is_cut_and_marks_what_it_left_out() {
    let text = format!("{}QUOTE{}", "a".repeat(500), "b".repeat(500));
    let start = text.find("QUOTE").unwrap();

    let (before, after) = surrounding(&text, start..start + 5);

    assert!(before.starts_with("<omitted-context bytes=\""), "{before}");
    assert!(before.ends_with(&"a".repeat(CONTEXT_BYTES)), "{before}");
    assert!(after.starts_with(&"b".repeat(CONTEXT_BYTES)), "{after}");
    assert!(after.ends_with("\"/>"), "{after}");
}

#[test]
fn a_reply_block_is_read_with_its_quote_and_answer() {
    let text = "Sure.\n<comment-reply>\n<quote>Hello</quote>\nIt means X.\n</comment-reply>\nDone.";

    let replies = comment_replies(text);

    assert_eq!(replies.len(), 1);
    assert_eq!(replies[0].quote.as_deref(), Some("Hello"));
    assert_eq!(replies[0].text, "It means X.");
}

#[test]
fn the_transcript_shows_the_agent_text_without_its_reply_blocks() {
    let text = "Sure.\n<comment-reply>\n<quote>Hello</quote>\nIt means X.\n</comment-reply>\nDone.";

    assert_eq!(without_replies(text), "Sure.\nDone.");
}

#[test]
fn a_reply_block_still_streaming_is_hidden_until_it_closes() {
    let text = "Sure.\n<comment-reply>\n<quote>Hel";

    assert!(comment_replies(text).is_empty());
    assert_eq!(without_replies(text), "Sure.");
}

#[test]
fn a_reply_tag_inside_a_line_is_not_a_reply_block() {
    let text = "Use `<comment-reply>` blocks.";

    assert!(comment_replies(text).is_empty());
    assert_eq!(without_replies(text), text);
}

#[test]
fn a_reply_joins_the_chain_of_the_comment_whose_quote_it_names() {
    let first = group("alpha", "About alpha?");
    let second = group("beta", "About beta?");
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![first.clone(), second],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<quote>beta</quote>\nBeta it is.\n</comment-reply>",
        )],
    );

    let threads = comment_threads(&[person.clone(), agent.clone()]);

    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].group, first);
    assert!(threads[0].replies.is_empty());
    assert_eq!(threads[1].delivered_in, person.id);
    assert_eq!(
        threads[1].replies,
        vec![CommentReply {
            message: agent.id,
            text: "Beta it is.".to_owned(),
        }]
    );
}

#[test]
fn a_reply_with_an_elided_quote_finds_its_comment() {
    let long = group("The first part, a long middle and the very end", "Long?");
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments { groups: vec![long] })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<quote>The first part[...]very end</quote>\nOk.\n</comment-reply>",
        )],
    );

    let threads = comment_threads(&[person, agent]);

    assert_eq!(threads[0].replies.len(), 1);
}

#[test]
fn a_comment_sent_again_with_its_chain_continues_the_same_thread() {
    let original = group("alpha", "About alpha?");
    let first = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![original.clone()],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<quote>alpha</quote>\nIt is.\n</comment-reply>",
        )],
    );
    let mut continued = original;
    continued
        .comments
        .push(CommentEntry::new(AGENT_AUTHOR, "It is."));
    continued.comments.push(CommentEntry::new("Felipe", "Why?"));
    let second = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![continued.clone()],
        })],
    );

    let threads = comment_threads(&[first, agent, second.clone()]);

    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].group, continued);
    assert_eq!(threads[0].delivered_in, second.id);
    assert!(
        threads[0].replies.is_empty(),
        "the chain holds the reply now"
    );
}

#[test]
fn a_comments_block_counts_its_comments_for_the_message_label() {
    let comments = Comments {
        groups: vec![group("a", "A?"), group("b", "B?")],
    };

    assert_eq!(comments.label(), "2 comments");
    assert_eq!(
        Comments {
            groups: vec![group("a", "A?")]
        }
        .label(),
        "1 comment"
    );
}

#[test]
fn replies_resolve_context_and_comment_text_and_skip_ambiguous_or_unknown_selectors() {
    let first = CommentGroup {
        before: "First ".to_owned(),
        ..group("token", "About alpha?")
    };
    let second = CommentGroup {
        before: "Second ".to_owned(),
        ..group("token", "About beta?")
    };
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![first, second],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(concat!(
            "<comment-reply>\n<quote>token</quote>\nAmbiguous.\n</comment-reply>\n",
            "<comment-reply>\n<quote>unknown</quote>\nUnknown.\n</comment-reply>\n",
            "<comment-reply>\n<context>First <quote>token</quote></context>\nAlpha.\n</comment-reply>\n",
            "<comment-reply>\n<quote>token</quote>\n<comment from=\"Felipe\">About beta?</comment>\nBeta.\n</comment-reply>",
        ))],
    );

    let threads = comment_threads(&[person, agent]);

    assert_eq!(threads[0].replies.len(), 1);
    assert_eq!(threads[0].replies[0].text, "Alpha.");
    assert_eq!(threads[1].replies.len(), 1);
    assert_eq!(threads[1].replies[0].text, "Beta.");
}

#[test]
fn delivering_a_followup_written_before_the_agents_reply_keeps_both() {
    let mut original = group("token", "How many?");
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![original.clone()],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<quote>token</quote>\nOne.\n</comment-reply>",
        )],
    );
    original
        .comments
        .push(CommentEntry::new("Felipe", "Per call?"));
    let followup = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![original],
        })],
    );

    let threads = comment_threads(&[person, agent, followup]);

    assert_eq!(threads.len(), 1);
    assert_eq!(
        threads[0].chain(),
        [
            CommentEntry::new("Felipe", "How many?"),
            CommentEntry::new(AGENT_AUTHOR, "One."),
            CommentEntry::new("Felipe", "Per call?"),
        ]
    );
}

#[test]
fn independently_created_comments_on_the_same_excerpt_stay_separate() {
    let first = group("token", "How many?");
    let second = CommentGroup {
        id: Some(CommentId::new()),
        ..first.clone()
    };
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![first.clone(), second.clone()],
        })],
    );

    let threads = comment_threads(&[person]);

    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].group, first);
    assert_eq!(threads[1].group, second);
}

#[test]
fn a_reply_still_streaming_joins_its_chain_as_far_as_it_came() {
    let delivered = group("beta", "About beta?");
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![delivered],
        })],
    );
    let threads = comment_threads(&[person]);
    let live = MessageId::new();

    let streaming = with_live_replies(
        &threads,
        live,
        &["Ok.\n<comment-reply>\n<quote>beta</quote>\nBeta it\n</comm"],
        None,
    );
    let selector_only = with_live_replies(&threads, live, &["<comment-reply>\n<quote>be"], None);
    let closed = with_live_replies(
        &threads,
        live,
        &["<comment-reply>\n<quote>beta</quote>\nBeta it is.\n</comment-reply>"],
        None,
    );

    assert_eq!(
        streaming[0].replies,
        vec![CommentReply {
            message: live,
            text: "Beta it".to_owned(),
        }]
    );
    assert!(selector_only[0].replies.is_empty());
    assert_eq!(closed[0].chain()[1].text, "Beta it is.");
    assert!(
        threads[0].replies.is_empty(),
        "the recorded chains stay as they were"
    );
}

#[test]
fn an_identical_reply_to_another_comment_appears_while_streaming() {
    let delivered = group("beta", "About beta?");
    let other = group("gamma", "About gamma?");
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![delivered, other],
        })],
    );
    let reply = "<comment-reply>\n<quote>beta</quote>\nYes.\n</comment-reply>";
    let agent = message(Role::Assistant, vec![text(reply)]);
    let threads = comment_threads(&[person, agent]);

    let shown = with_live_replies(
        &threads,
        MessageId::new(),
        &["<comment-reply>\n<comment from=\"Felipe\">About gamma?</comment>\nYes."],
        None,
    );

    assert_eq!(shown[0].replies.len(), 1);
    assert_eq!(shown[1].replies[0].text, "Yes.");
}

#[test]
fn a_comment_keeps_its_time_only_when_it_has_one() {
    let written = CommentEntry::new("Pessoa", "revise").at(Timestamp::from_millis(7));
    let plain = CommentEntry::new("Pessoa", "revise");

    let json = serde_json::to_value(&written).unwrap();

    assert_eq!(json["created_at"], 7);
    assert!(
        serde_json::to_value(&plain)
            .unwrap()
            .get("created_at")
            .is_none()
    );
    let read: CommentEntry =
        serde_json::from_value(serde_json::json!({"from": "Pessoa", "text": "revise"})).unwrap();
    assert_eq!(read, plain);
    assert_eq!(
        serde_json::from_value::<CommentEntry>(json).unwrap(),
        written
    );
}

fn file_group(path: &str, quote: &str, text: &str) -> CommentGroup {
    CommentGroup {
        file: Some(FileExcerpt {
            root: "/work/cortex".to_owned(),
            path: path.to_owned(),
            diff: None,
            start: TextPoint::new(2, 5),
            end: TextPoint::new(2, 5 + u32::try_from(quote.len()).unwrap()),
            lines: vec![
                ExcerptLine {
                    number: 1,
                    prefix: None,
                    text: "fn main() {".to_owned(),
                    selected: false,
                    model_selection: None,
                },
                ExcerptLine {
                    number: 2,
                    prefix: None,
                    text: format!("    {quote}"),
                    selected: true,
                    model_selection: None,
                },
                ExcerptLine {
                    number: 3,
                    prefix: None,
                    text: "}".to_owned(),
                    selected: false,
                    model_selection: None,
                },
            ],
        }),
        ..group(quote, text)
    }
}

#[test]
fn a_reply_that_names_the_file_joins_the_file_comment_and_not_one_with_the_same_quote() {
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![
                group("run()", "In the transcript?"),
                file_group("src/main.rs", "run()", "In the file?"),
            ],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<file>src/main.rs</file>\n<quote>run()</quote>\nIt starts the loop.\n</comment-reply>",
        )],
    );

    let threads = comment_threads(&[person, agent]);

    assert!(threads[0].replies.is_empty());
    assert_eq!(threads[1].replies.len(), 1);
    assert_eq!(threads[1].replies[0].text, "It starts the loop.");
}

#[test]
fn a_file_comment_reaches_the_model_with_its_file_numbered_lines_and_a_reply_scaffold() {
    let comments = Comments {
        groups: vec![file_group("src/main.rs", "run()", "Why here?")],
    };

    assert_eq!(
        comments.as_model_text(),
        "<comments>\n  <file>src/main.rs</file>\n  <context>\n\
         Captured selection: 2:5 to 2:10 (end exclusive; 1-based lines and UTF-8 byte columns).\n\
         \x20    1 fn main() {\n\
         \x20    2     <quote>run()</quote>\n\
         \x20    3 }\n  </context>\n  \
         <comment from=\"Felipe\">Why here?</comment>\n  \
         <reply-with>\n<comment-reply>\n<file>src/main.rs</file>\n</comment-reply>\n  </reply-with>\n\
         </comments>"
    );
}

#[test]
fn the_reply_scaffold_adds_the_quote_when_another_comment_is_on_the_same_file() {
    let comments = Comments {
        groups: vec![
            file_group("src/main.rs", "run()", "Why here?"),
            file_group("src/main.rs", "stop()", "And here?"),
        ],
    };

    let text = comments.as_model_text();

    assert!(
        text.contains(
            "<reply-with>\n<comment-reply>\n<file>src/main.rs</file>\n<quote>run()</quote>\n</comment-reply>"
        ),
        "{text}"
    );
}

#[test]
fn a_reply_file_selector_names_the_file_exactly() {
    let person = message(
        Role::User,
        vec![ContentBlock::Comments(Comments {
            groups: vec![file_group("src/main.rs", "run()", "Why here?")],
        })],
    );
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<file>src/[...].rs</file>\nNo.\n</comment-reply>\n<comment-reply>\n<file>src/main.rs</file>\nYes.\n</comment-reply>",
        )],
    );

    let threads = comment_threads(&[person, agent]);

    assert_eq!(threads[0].replies.len(), 1);
    assert_eq!(threads[0].replies[0].text, "Yes.");
}

#[test]
fn the_file_only_reply_scaffold_answers_the_comment_delivered_in_this_turn() {
    let deliver = |quote, comment| {
        message(
            Role::User,
            vec![ContentBlock::Comments(Comments {
                groups: vec![file_group("src/main.rs", quote, comment)],
            })],
        )
    };
    let earlier = deliver("run()", "First question");
    let current = deliver("stop()", "Second question");
    let live = with_live_replies(
        &comment_threads([&earlier, &current]),
        MessageId::new(),
        &["<comment-reply>\n<file>src/main.rs</file>\nSecond answer."],
        Some(current.id),
    );
    assert!(live[0].replies.is_empty());
    assert_eq!(live[1].replies[0].text, "Second answer.");
    let agent = message(
        Role::Assistant,
        vec![text(
            "<comment-reply>\n<file>src/main.rs</file>\nSecond answer.\n</comment-reply>",
        )],
    );

    let threads = comment_threads(&[earlier, current, agent]);

    assert!(threads[0].replies.is_empty());
    assert_eq!(threads[1].replies.len(), 1);
    assert_eq!(threads[1].replies[0].text, "Second answer.");
}
