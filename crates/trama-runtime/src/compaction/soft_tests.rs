// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_core::{
    CompactionContent, ContentBlock, Message, MessageId, Role, ThreadId, Timestamp, TurnId,
};

use super::trimmed;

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

fn call(id: &str, tool: &str) -> Message {
    message(
        Role::Assistant,
        vec![ContentBlock::ToolUse {
            id: id.to_owned(),
            name: tool.to_owned(),
            input: serde_json::json!({}),
        }],
    )
}

fn result(id: &str, content: &str) -> Message {
    message(
        Role::User,
        vec![ContentBlock::ToolResult {
            tool_use_id: id.to_owned(),
            content: content.to_owned(),
            is_error: false,
        }],
    )
}

fn text(role: Role, text: &str) -> Message {
    message(
        role,
        vec![ContentBlock::Text {
            text: text.to_owned(),
        }],
    )
}

fn calls(content: &CompactionContent) -> Vec<(&str, &str, &str)> {
    let CompactionContent::Soft { truncated } = content else {
        panic!("a soft marker: {content:?}");
    };
    truncated
        .iter()
        .map(|call| {
            (
                call.tool_use_id.as_str(),
                call.tool.as_str(),
                call.content.as_str(),
            )
        })
        .collect()
}

#[test]
fn the_oldest_results_are_trimmed_until_the_thread_fits_the_budget() {
    let messages = vec![
        text(Role::User, "Look"),
        call("toolu_1", "terminal"),
        result("toolu_1", &"a".repeat(1_000)),
        call("toolu_2", "read_file"),
        result("toolu_2", &"b".repeat(1_000)),
        call("toolu_3", "grep"),
        result("toolu_3", &"c".repeat(1_000)),
        text(Role::Assistant, "Done"),
    ];

    // About 3 KB, of which the first result is enough to cut below 2.5 KB.
    let one = trimmed(&messages, 2_500).unwrap();
    assert_eq!(
        calls(&one),
        [(
            "toolu_1",
            "terminal",
            "[Trimmed by soft compaction: 1000 bytes of this tool result were removed.]"
        )]
    );
    // Below 1.5 KB, the first two go.
    let two = trimmed(&messages, 1_500).unwrap();
    let ids: Vec<&str> = calls(&two).iter().map(|call| call.0).collect();
    assert_eq!(ids, ["toolu_1", "toolu_2"]);
    // Within the budget, nothing is trimmed.
    assert_eq!(trimmed(&messages, 64 * 1024), None);
}

#[test]
fn the_results_of_the_newest_message_stay_whole() {
    let messages = vec![
        call("toolu_1", "terminal"),
        result("toolu_1", &"a".repeat(1_000)),
    ];

    assert_eq!(trimmed(&messages, 10), None);
}

#[test]
fn a_trimmed_or_short_result_is_not_trimmed_again() {
    let mut messages = vec![
        call("toolu_1", "terminal"),
        result("toolu_1", &"y".repeat(4_000)),
        call("toolu_2", "terminal"),
        result("toolu_2", "ok"),
        text(Role::Assistant, &"z".repeat(500)),
    ];
    let first = trimmed(&messages, 100).unwrap();
    let kept = calls(&first)[0].2.to_owned();
    messages[1] = result("toolu_1", &kept);

    // The thread is still over the budget, but only its text and short results are left.
    assert_eq!(trimmed(&messages, 100), None);
}
