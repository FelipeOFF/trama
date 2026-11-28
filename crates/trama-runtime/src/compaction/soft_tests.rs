// Assertions fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use trama_core::{
    CompactionContent, ContentBlock, Message, MessageId, Role, ThreadId, Timestamp, TurnId,
};

use super::{HEAD_CHARS, PRESERVE_RECENT_MESSAGES, trimmed};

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

/// Messages enough after the old results that they fall out of the preserved ones.
fn recent() -> Vec<Message> {
    (0..PRESERVE_RECENT_MESSAGES)
        .map(|index| {
            message(
                Role::Assistant,
                vec![ContentBlock::Text {
                    text: format!("Step {index}"),
                }],
            )
        })
        .collect()
}

#[test]
fn old_long_results_keep_their_head_and_short_or_recent_ones_stay_whole() {
    let long = "x".repeat(HEAD_CHARS * 3);
    let mut messages = vec![
        call("toolu_1", "terminal"),
        result("toolu_1", &long),
        call("toolu_2", "read_file"),
        result("toolu_2", "short"),
    ];
    messages.extend(recent());
    messages.push(call("toolu_3", "grep"));
    messages.push(result("toolu_3", &long));

    let Some(CompactionContent::Soft { truncated }) = trimmed(&messages) else {
        panic!("the old long result is trimmed");
    };

    assert_eq!(truncated.len(), 1);
    assert_eq!(truncated[0].tool_use_id, "toolu_1");
    assert_eq!(truncated[0].tool, "terminal");
    assert!(truncated[0].content.starts_with(&"x".repeat(HEAD_CHARS)));
    assert!(
        truncated[0].content.ends_with(
            "[Trimmed by soft compaction: 600 more characters of this tool result were removed.]"
        ),
        "{}",
        truncated[0].content
    );
}

#[test]
fn nothing_is_trimmed_when_no_old_result_is_long() {
    let mut messages = vec![call("toolu_1", "terminal"), result("toolu_1", "ok")];
    messages.extend(recent());

    assert_eq!(trimmed(&messages), None);
}

#[test]
fn a_trimmed_result_is_not_trimmed_again() {
    let mut messages = vec![
        call("toolu_1", "terminal"),
        result("toolu_1", &"y".repeat(HEAD_CHARS * 4)),
    ];
    messages.extend(recent());
    let Some(CompactionContent::Soft { truncated }) = trimmed(&messages) else {
        panic!("the old long result is trimmed");
    };
    messages[1] = result("toolu_1", &truncated[0].content);

    assert_eq!(trimmed(&messages), None);
}
