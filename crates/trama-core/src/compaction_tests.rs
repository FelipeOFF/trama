// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::json;

use super::*;
use crate::evolution;

fn anthropic(content: &str) -> CompactionContent {
    CompactionContent::Native {
        response_prefix: 0,
        native: NativeCompaction::Anthropic {
            content: content.to_owned(),
        },
    }
}

fn responses() -> CompactionContent {
    CompactionContent::Native {
        response_prefix: 0,
        native: NativeCompaction::Responses {
            id: Some("cmp_1".to_owned()),
            encrypted_content: "cifrado".to_owned(),
        },
    }
}

fn jev() -> CompactionContent {
    CompactionContent::Jev {
        removed: vec![RemovedCall {
            tool_use_id: "toolu_1".to_owned(),
            tool: "grep".to_owned(),
        }],
        truncated: vec![TruncatedCall {
            tool_use_id: "toolu_2".to_owned(),
            tool: "read_file".to_owned(),
            content: "1 fn main() {\n[fast-jev-compaction truncated 900 chars]".to_owned(),
        }],
    }
}

#[test]
fn each_content_names_how_the_thread_was_compacted() {
    let summary = CompactionContent::Summary {
        text: "Resumo.".to_owned(),
    };
    let methods: Vec<_> = [summary, anthropic("Resumo."), responses(), jev()]
        .iter()
        .map(|content| content.method().as_str())
        .collect();

    assert_eq!(methods, ["summary", "anthropic", "responses", "jev"]);
}

#[test]
fn the_jev_marker_keeps_the_removed_and_truncated_calls_and_no_summary() {
    let (version, stored) = evolution::encode(&jev()).unwrap();

    assert_eq!(version, 3);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
        json!({
            "method": "jev",
            "removed": [{ "tool_use_id": "toolu_1", "tool": "grep" }],
            "truncated": [{
                "tool_use_id": "toolu_2",
                "tool": "read_file",
                "content": "1 fn main() {\n[fast-jev-compaction truncated 900 chars]",
            }],
        })
    );
    assert_eq!(
        evolution::decode::<CompactionContent>(version, &stored)
            .unwrap()
            .value,
        jev()
    );
    assert_eq!(jev().readable_summary(), None);
    assert_eq!(jev().response_prefix(), 0);
}

#[test]
fn markers_of_the_previous_version_are_read_as_they_were() {
    let summary = CompactionContent::Summary {
        text: "Resumo.".to_owned(),
    };
    let (_, stored) = evolution::encode(&summary).unwrap();

    let decoded = evolution::decode::<CompactionContent>(2, &stored).unwrap();

    assert_eq!(decoded.value, summary);
    assert_eq!(decoded.evolved_from, Some(2));
}

#[test]
fn the_summary_can_be_read_except_in_the_cipher_of_the_responses() {
    let summary = CompactionContent::Summary {
        text: "Resumo.".to_owned(),
    };

    assert_eq!(summary.readable_summary(), Some("Resumo."));
    assert_eq!(
        anthropic("Da Anthropic.").readable_summary(),
        Some("Da Anthropic.")
    );
    assert_eq!(responses().readable_summary(), None);
}

#[test]
fn the_content_is_stored_tagged_by_method_and_api() {
    let (version, stored) = evolution::encode(&responses()).unwrap();

    assert_eq!(version, 3);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
        json!({
            "method": "native", "response_prefix": 0,
            "native": { "api": "responses", "id": "cmp_1", "encrypted_content": "cifrado" },
        })
    );
    assert_eq!(
        evolution::decode::<CompactionContent>(version, &stored)
            .unwrap()
            .value,
        responses()
    );
}

#[test]
fn old_markers_keep_the_whole_response_and_new_markers_remember_the_compacted_prefix() {
    let old = json!({ "method": "native", "native": {
        "api": "responses", "id": "cmp_1", "encrypted_content": "cifrado"
    }})
    .to_string();
    let decoded = evolution::decode::<CompactionContent>(1, &old).unwrap();
    assert_eq!(decoded.evolved_from, Some(1));
    assert_eq!(decoded.value, responses());
    assert_eq!(decoded.value.response_prefix(), 0);
    let content = CompactionContent::Native {
        native: NativeCompaction::Responses {
            id: None,
            encrypted_content: "novo".to_owned(),
        },
        response_prefix: 2,
    };
    let (version, encoded) = evolution::encode(&content).unwrap();
    assert_eq!(
        evolution::decode::<CompactionContent>(version, &encoded)
            .unwrap()
            .value,
        content
    );
    assert_eq!(content.response_prefix(), 2);
}
