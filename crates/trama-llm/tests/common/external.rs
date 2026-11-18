//! O turno de um agente externo no transcript e o texto que ele vira no request de cada API.

use serde_json::json;
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalMessage, ExternalSession, ExternalToolCall,
    MessageKind, ToolCallSection, ToolCallStatus,
};
use trama_core::{ContentBlock, Message, Role};

use super::blocks;

/// O texto em que [`agent_turn`] chega ao provider: a resposta e o card da tool call, sem o
/// pensamento nem o estado da sessão.
pub const AGENT_TURN_TEXT: &str = "Vou ler.\n\nChamada de ferramenta: Lendo src/main.rs (concluída)\nEntrada:\n```json\n{\n  \"path\": \"src/main.rs\"\n}\n```\nSaída:\n```\nfn main() {}\n```";

/// O turno de um agente externo: um pensamento, uma resposta, o card de uma tool call concluída
/// e o estado da sessão.
pub fn agent_turn() -> Message {
    let agent_message = |kind, text: &str| {
        ContentBlock::External(ExternalBlock::Message(ExternalMessage {
            kind,
            message_id: "m1".to_owned(),
            content: vec![ExternalContent::Text {
                text: text.to_owned(),
            }],
        }))
    };
    let card = ExternalToolCall {
        title: Some("Lendo src/main.rs".to_owned()),
        status: ToolCallStatus::Completed,
        raw_input: Some(json!({ "path": "src/main.rs" })),
        sections: vec![ToolCallSection::Content(ExternalContent::Text {
            text: "fn main() {}".to_owned(),
        })],
        ..ExternalToolCall::new("toolu_1")
    };
    blocks(
        Role::Assistant,
        vec![
            agent_message(MessageKind::Thought, "Vou abrir o arquivo."),
            agent_message(MessageKind::Agent, "Vou ler."),
            ContentBlock::External(ExternalBlock::ToolCall(card)),
            ContentBlock::External(ExternalBlock::Session(ExternalSession::default())),
        ],
    )
}
