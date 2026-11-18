// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use super::*;
use crate::evolution::{decode, encode};

/// Os blocos depois de gravados e lidos de volta, que não podem ter evoluído no caminho.
fn stored_and_read(blocks: &[ContentBlock]) -> Vec<ContentBlock> {
    let (version, json) = encode(&MessageContent {
        blocks: blocks.to_vec(),
    })
    .unwrap();
    let decoded = decode::<MessageContent>(version, &json).unwrap();
    assert_eq!(decoded.evolved_from, None);
    decoded.value.blocks
}

#[test]
fn an_anthropic_thinking_with_empty_text_keeps_its_signature_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::Anthropic {
        thinking: String::new(),
        signature: "EosnCkYICxIMMb3LzNrMu+/8w2hUQXcLnbVx3XJ0dGNoRZ==".to_owned(),
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn an_anthropic_redacted_thinking_keeps_its_opaque_data_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::AnthropicRedacted {
        data: "EmwKAhgBEgy3va3pzix/LafPsn4aDFIT2Xlxh0L5L8rLVyIwxtE3rAFBa8cr3qpPkNRj2YfWXGmKDxH4mPnZ5sQ7vB5URj2pY=".to_owned(),
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn a_responses_encrypted_reasoning_keeps_its_item_id_content_and_summary_through_storage() {
    let blocks = [ContentBlock::Thinking(Reasoning::Responses {
        id: "rs_6876cf02e0bc8192b74af0fb64b715ff06fa2fcced15a5ac".to_owned(),
        encrypted_content: "gAAAAABoaH_9vK3x1Wm/Lw+QzR8sT2pYc0dVn4uJ6eFgHiKaLbMcNdOe==".to_owned(),
        summary: vec![
            "**Lendo o main**\n\nVou abrir o arquivo.".to_owned(),
            "**Conferindo os testes**".to_owned(),
        ],
    })];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn a_gemini_thought_keeps_its_signature_through_storage() {
    let blocks = [
        ContentBlock::Thinking(Reasoning::Gemini {
            thinking: "**Planejando a leitura**".to_owned(),
            signature: "CiQB0e2Kb3vX9mN+8pQ/rS7tU6wY5zA4bC3dE2fG1hI0jK==".to_owned(),
        }),
        ContentBlock::Thinking(Reasoning::Gemini {
            thinking: String::new(),
            signature: "CiUB0e2Kb7Zl/9xW+3qR6sT5uV4wX3yZ2aB1cD0eF9gH8i==".to_owned(),
        }),
    ];

    assert_eq!(stored_and_read(&blocks), blocks);
}

#[test]
fn every_block_round_trips_through_json() {
    let blocks = vec![
        ContentBlock::Text {
            text: "olá".to_owned(),
        },
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking: "pensando".to_owned(),
            signature: "assinatura".to_owned(),
        }),
        ContentBlock::ToolUse {
            id: "toolu_1".to_owned(),
            name: "read_file".to_owned(),
            input: serde_json::json!({ "path": "src/main.rs" }),
        },
        ContentBlock::ToolResult {
            tool_use_id: "toolu_1".to_owned(),
            content: "fn main() {}".to_owned(),
            is_error: false,
        },
    ];

    let json = serde_json::to_string(&blocks).unwrap();
    let back: Vec<ContentBlock> = serde_json::from_str(&json).unwrap();

    assert_eq!(back, blocks);
    assert!(json.contains(r#""type":"tool_use""#));
}

#[test]
fn content_stored_as_a_bare_v1_list_reads_as_the_current_version_with_the_same_blocks() {
    let v1 = r#"[{"type":"text","text":"olá"},{"type":"tool_result","tool_use_id":"toolu_1","content":"ok"}]"#;

    let decoded = decode::<MessageContent>(1, v1).unwrap();

    assert_eq!(decoded.evolved_from, Some(1));
    assert_eq!(
        decoded.value.blocks,
        [
            ContentBlock::Text {
                text: "olá".to_owned(),
            },
            ContentBlock::ToolResult {
                tool_use_id: "toolu_1".to_owned(),
                content: "ok".to_owned(),
                is_error: false,
            },
        ]
    );
    let (version, json) = encode(&decoded.value).unwrap();
    assert_eq!(version, 3);
    assert!(json.starts_with(r#"{"blocks":[{"type":"text""#));
}

#[test]
fn content_stored_at_v2_reads_its_signed_thinking_as_anthropic_and_the_rest_without_opaque_data() {
    let v2 = r#"{"blocks":[{"type":"thinking","thinking":"","signature":"EqQBCgIYAhIM1gbcDa9GJwZA2b=="},{"type":"thinking","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#;

    let decoded = decode::<MessageContent>(2, v2).unwrap();

    assert_eq!(decoded.evolved_from, Some(2));
    assert_eq!(
        decoded.value.blocks,
        [
            ContentBlock::Thinking(Reasoning::Anthropic {
                thinking: String::new(),
                signature: "EqQBCgIYAhIM1gbcDa9GJwZA2b==".to_owned(),
            }),
            ContentBlock::Thinking(Reasoning::Plain {
                thinking: "vou ler".to_owned(),
            }),
            ContentBlock::Text {
                text: "li o main".to_owned(),
            },
        ]
    );
}

#[test]
fn roles_have_their_stored_names_and_read_back_from_them() {
    let names: Vec<_> = Role::ALL.into_iter().map(Role::as_str).collect();
    assert_eq!(names, ["system", "user", "assistant"]);
    for role in Role::ALL {
        assert_eq!(role.as_str().parse::<Role>(), Ok(role));
    }
    assert_eq!(
        "tool".parse::<Role>(),
        Err(UnknownName {
            kind: "Role",
            value: "tool".to_owned()
        })
    );
}
