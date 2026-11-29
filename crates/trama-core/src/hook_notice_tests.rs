// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use crate::evolution::{decode, encode};
use crate::{ContentBlock, HookEvent, HookNotice, HookNoticeKind, MessageContent};

fn blocked() -> HookNotice {
    HookNotice {
        event: HookEvent::PreToolUse,
        subject: Some("Bash".to_owned()),
        hook: "./confere.sh".to_owned(),
        kind: HookNoticeKind::Blocked,
        text: "rm é proibido".to_owned(),
    }
}

#[test]
fn a_hook_notice_keeps_its_event_tool_hook_and_text_through_storage() {
    let blocks = vec![
        ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "negado".to_owned(),
            is_error: true,
        },
        ContentBlock::Hook(blocked()),
    ];

    let (version, stored) = encode(&MessageContent {
        blocks: blocks.clone(),
    })
    .unwrap();

    assert_eq!(version, 10);
    let stored: serde_json::Value = serde_json::from_str(&stored).unwrap();
    assert_eq!(
        stored["blocks"][1],
        json!({
            "type": "hook",
            "event": "PreToolUse",
            "subject": "Bash",
            "hook": "./confere.sh",
            "kind": "blocked",
            "text": "rm é proibido",
        })
    );
    let read = decode::<MessageContent>(version, &stored.to_string()).unwrap();
    assert_eq!(read.value.blocks, blocks);
}

#[test]
fn content_from_before_the_hook_notices_still_reads() {
    let read =
        decode::<MessageContent>(4, r#"{"blocks": [{"type": "text", "text": "oi"}]}"#).unwrap();

    assert_eq!(
        read.value.blocks,
        [ContentBlock::Text {
            text: "oi".to_owned()
        }]
    );
    assert_eq!(read.evolved_from, Some(4));
}

#[test]
fn a_notice_with_an_event_that_does_not_exist_is_refused() {
    let notice = json!({
        "event": "PreToolUze",
        "hook": "./confere.sh",
        "kind": "failed",
        "text": "",
    });

    let error = serde_json::from_value::<HookNotice>(notice).unwrap_err();

    assert!(error.to_string().contains("PreToolUze"), "{error}");
}
