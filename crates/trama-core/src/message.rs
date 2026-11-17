//! Mensagens do transcript, com conteúdo em blocos tipados.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::evolution::{Evolving, Step};
use crate::names::{self, UnknownName};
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
    /// Todos os papéis.
    pub const ALL: [Role; 3] = [Role::System, Role::User, Role::Assistant];

    /// O nome do papel, como ele fica gravado.
    pub const fn as_str(self) -> &'static str {
        match self {
            Role::System => "system",
            Role::User => "user",
            Role::Assistant => "assistant",
        }
    }
}

impl FromStr for Role {
    type Err = UnknownName;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        names::parse(&Self::ALL, Self::as_str, "Role", text)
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

/// O conteúdo de uma mensagem como ele é gravado: os blocos dentro de um objeto, que pode ganhar
/// campos sem mudar de forma.
///
/// Versões: a v1 era a lista de blocos solta; a v2 põe a lista em `blocks`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageContent {
    /// Os blocos, em ordem.
    pub blocks: Vec<ContentBlock>,
}

impl Evolving for MessageContent {
    const KIND: &'static str = "message_content";
    const CURRENT: u32 = 2;
    const STEPS: &'static [Step] = &[Step {
        from: 1,
        evolve: wrap_blocks,
    }];
}

/// v1 → v2: a lista de blocos passa para o campo `blocks`.
fn wrap_blocks(value: Value) -> Result<Value, String> {
    if !value.is_array() {
        return Err("a v1 do conteúdo é uma lista de blocos".to_owned());
    }
    Ok(json!({ "blocks": value }))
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
    use crate::evolution::{decode, encode};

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
        assert_eq!(version, 2);
        assert!(json.starts_with(r#"{"blocks":[{"type":"text""#));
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
}
