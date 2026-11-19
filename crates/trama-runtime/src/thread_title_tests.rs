//! A conversa que vai no pedido de título: o texto da pessoa e do agente e os nomes das tools,
//! sem as saídas delas, inclusive numa thread com turnos do Claude Agent (blocos externos).

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use trama_core::external::{ExternalToolCall, ToolCallSection, ToolCallStatus, ToolKind};

use super::*;

fn message(content: Vec<ExternalContent>) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(
        trama_core::external::ExternalMessage {
            kind: MessageKind::Agent,
            message_id: "m1".to_owned(),
            content,
        },
    ))
}

#[test]
fn a_tool_call_card_goes_by_name_without_input_output_or_diff() {
    let secret = "SEGREDO=chave-super-secreta";
    let card = ExternalToolCall {
        tool_call_id: "call-1".into(),
        name: Some("terminal".to_owned()),
        title: None,
        kind: ToolKind::Execute,
        status: ToolCallStatus::Completed,
        locations: Vec::new(),
        raw_input: Some(serde_json::json!({"command": format!("cat {secret}")})),
        raw_output: Some(serde_json::json!(secret)),
        sections: vec![ToolCallSection::Content(ExternalContent::Text {
            text: secret.to_owned(),
        })],
    };
    let mut text = String::new();

    said(
        &mut text,
        "AGENT",
        &[ContentBlock::External(ExternalBlock::ToolCall(card))],
    );

    assert_eq!(text, "AGENT: [called the tool terminal]\n\n");
    assert!(!text.contains("SEGREDO"), "{text}");
}

#[test]
fn the_title_of_the_card_names_the_tool_when_there_is_no_name() {
    let card = ExternalToolCall {
        title: Some("Lendo o arquivo".to_owned()),
        ..ExternalToolCall::new("call-1")
    };
    let mut text = String::new();

    said(
        &mut text,
        "AGENT",
        &[ContentBlock::External(ExternalBlock::ToolCall(card))],
    );

    assert_eq!(text, "AGENT: [called the tool Lendo o arquivo]\n\n");
}

#[test]
fn an_agent_message_goes_with_its_text_only() {
    let mut text = String::new();
    let blocks = vec![
        message(vec![
            ExternalContent::Text {
                text: "Vou ver.".to_owned(),
            },
            ExternalContent::Image {
                mime_type: "image/png".to_owned(),
                data: "aW1hZ2Vt".to_owned(),
                uri: None,
            },
        ]),
        ContentBlock::External(ExternalBlock::Message(
            trama_core::external::ExternalMessage {
                kind: MessageKind::User,
                message_id: "m2".to_owned(),
                content: vec![ExternalContent::Text {
                    text: "eco da pessoa".to_owned(),
                }],
            },
        )),
        ContentBlock::External(ExternalBlock::Message(
            trama_core::external::ExternalMessage {
                kind: MessageKind::Thought,
                message_id: "m3".to_owned(),
                content: vec![ExternalContent::Text {
                    text: "raciocínio".to_owned(),
                }],
            },
        )),
    ];

    said(&mut text, "AGENT", &blocks);

    assert_eq!(text, "AGENT: Vou ver.\n\n");
}
