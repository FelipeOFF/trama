// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use serde_json::json;

use super::*;
use crate::evolution;

fn anthropic(content: &str) -> CompactionContent {
    CompactionContent::Native {
        native: NativeCompaction::Anthropic {
            content: content.to_owned(),
        },
    }
}

fn responses() -> CompactionContent {
    CompactionContent::Native {
        native: NativeCompaction::Responses {
            id: Some("cmp_1".to_owned()),
            encrypted_content: "cifrado".to_owned(),
        },
    }
}

#[test]
fn each_content_names_how_the_thread_was_compacted() {
    let summary = CompactionContent::Summary {
        text: "Resumo.".to_owned(),
    };
    let methods: Vec<_> = [summary, anthropic("Resumo."), responses()]
        .iter()
        .map(|content| content.method().as_str())
        .collect();

    assert_eq!(methods, ["summary", "anthropic", "responses"]);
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

    assert_eq!(version, 1);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
        json!({
            "method": "native",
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
