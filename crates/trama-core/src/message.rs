//! Mensagens do transcript, com conteúdo em blocos tipados.

use serde::{Deserialize, Serialize};

use crate::{MessageId, ThreadId, Timestamp, TurnId};

/// Quem fala numa mensagem.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Role {
    /// Instrução de sistema.
    System,
    /// A pessoa.
    User,
    /// O modelo.
    Assistant,
}

impl Role {
    /// O nome do papel, como ele fica gravado.
    pub const fn name(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

/// Um bloco de conteúdo de uma mensagem.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ContentBlock {
    /// Texto.
    Text {
        /// O texto.
        text: String,
    },
    /// Raciocínio do modelo.
    Thinking {
        /// O raciocínio.
        thinking: String,
        /// Assinatura que o provider devolve com o raciocínio.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        signature: Option<String>,
    },
    /// Uma chamada de tool feita pelo modelo.
    ToolUse {
        /// Id da chamada.
        id: String,
        /// Nome da tool.
        name: String,
        /// Argumentos da chamada.
        input: serde_json::Value,
    },
    /// O resultado de uma chamada de tool.
    ToolResult {
        /// Id da chamada respondida.
        tool_use_id: String,
        /// O conteúdo do resultado.
        content: String,
        /// Se a tool terminou com erro.
        #[serde(default)]
        is_error: bool,
    },
}

/// Um item do transcript dentro de um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    /// Id da mensagem.
    pub id: MessageId,
    /// A thread da mensagem.
    pub thread_id: ThreadId,
    /// O turno da mensagem.
    pub turn_id: TurnId,
    /// A posição da mensagem no turno, a partir de 0.
    pub seq: u32,
    /// Quem fala.
    pub role: Role,
    /// O conteúdo, em blocos.
    pub content: Vec<ContentBlock>,
    /// Quando a mensagem foi gravada.
    pub created_at: Timestamp,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_block_round_trips_through_json() {
        let blocks = vec![
            ContentBlock::Text {
                text: "olá".to_owned(),
            },
            ContentBlock::Thinking {
                thinking: "pensando".to_owned(),
                signature: Some("assinatura".to_owned()),
            },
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
    fn roles_have_their_stored_names() {
        let names: Vec<_> = [Role::System, Role::User, Role::Assistant]
            .into_iter()
            .map(Role::name)
            .collect();
        assert_eq!(names, ["system", "user", "assistant"]);
    }
}
