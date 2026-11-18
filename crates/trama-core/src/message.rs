//! Mensagens do transcript, com conteúdo em blocos tipados.

use std::str::FromStr;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::evolution::{Evolving, Step};
use crate::external::ExternalBlock;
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
    Text { text: String },
    /// Raciocínio do modelo.
    Thinking(Reasoning),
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
        content: String,
        /// Se a tool terminou com erro.
        #[serde(default)]
        is_error: bool,
    },
    /// Conteúdo de um agente externo, no formato do agente.
    External(ExternalBlock),
}

/// O raciocínio de um bloco, na forma da API que o produziu, com o dado que essa API exige receber
/// de volta no turno seguinte. O dado opaco é guardado como veio, sem interpretar.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "format", rename_all = "snake_case")]
pub enum Reasoning {
    /// Raciocínio sem dado para devolver, como o de uma API que não pede nada de volta ou o de um
    /// bloco que parou antes da assinatura.
    Plain { thinking: String },
    /// Bloco `thinking` da Messages da Anthropic. O texto vem vazio quando o modelo não o mostra.
    Anthropic { thinking: String, signature: String },
    /// Bloco `redacted_thinking` da Anthropic: só o dado cifrado, sem texto.
    AnthropicRedacted { data: String },
    /// Item `reasoning` da Responses, pedido com `store: false`.
    Responses {
        /// O id do item.
        id: String,
        /// O raciocínio cifrado.
        encrypted_content: String,
        /// Os trechos do resumo, em ordem.
        summary: Vec<String>,
    },
    /// Pensamento do Gemini com a `thoughtSignature` da parte. O texto vem vazio quando a
    /// assinatura chegou numa parte sem pensamento, como uma function call.
    Gemini { thinking: String, signature: String },
}

/// O conteúdo de uma mensagem como ele é gravado: os blocos dentro de um objeto, que pode ganhar
/// campos sem mudar de forma.
///
/// Versões: a v1 era a lista de blocos solta; a v2 põe a lista em `blocks`; a v3 diz em `format`
/// de que API veio cada raciocínio; a v4 aceita os blocos `external` de um agente externo.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MessageContent {
    /// Os blocos, em ordem.
    pub blocks: Vec<ContentBlock>,
}

impl Evolving for MessageContent {
    const KIND: &'static str = "message_content";
    const CURRENT: u32 = 4;
    const STEPS: &'static [Step] = &[
        Step {
            from: 1,
            evolve: wrap_blocks,
        },
        Step {
            from: 2,
            evolve: tag_reasoning_format,
        },
        Step {
            from: 3,
            evolve: admit_external_blocks,
        },
    ];
}

/// v1 → v2: a lista de blocos passa para o campo `blocks`.
fn wrap_blocks(value: Value) -> Result<Value, String> {
    if !value.is_array() {
        return Err("a v1 do conteúdo é uma lista de blocos".to_owned());
    }
    Ok(json!({ "blocks": value }))
}

/// v2 → v3: cada raciocínio ganha o `format`. A assinatura da v2 seguia a do `thinking` da
/// Anthropic, então o raciocínio assinado vira `anthropic`; sem assinatura, vira `plain`.
fn tag_reasoning_format(mut value: Value) -> Result<Value, String> {
    let blocks = value
        .get_mut("blocks")
        .and_then(Value::as_array_mut)
        .ok_or("a v2 do conteúdo é um objeto com a lista de blocos em blocks")?;
    for block in blocks.iter_mut().filter_map(Value::as_object_mut) {
        if block.get("type").and_then(Value::as_str) != Some("thinking") {
            continue;
        }
        let signed = block
            .get("signature")
            .is_some_and(|signature| !signature.is_null());
        if !signed {
            block.remove("signature");
        }
        let format = if signed { "anthropic" } else { "plain" };
        block.insert("format".to_owned(), format.into());
    }
    Ok(value)
}

/// v3 → v4: nada muda nos blocos da v3. A versão sobe para um binário que não conhece os blocos
/// externos recusar o conteúdo como mais novo, em vez de lê-lo como inválido.
fn admit_external_blocks(value: Value) -> Result<Value, String> {
    if !value.get("blocks").is_some_and(Value::is_array) {
        return Err("a v3 do conteúdo é um objeto com a lista de blocos em blocks".to_owned());
    }
    Ok(value)
}

/// Um item do transcript dentro de um turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub id: MessageId,
    pub thread_id: ThreadId,
    pub turn_id: TurnId,
    /// A posição da mensagem no turno, a partir de 0.
    pub seq: u32,
    /// Quem fala.
    pub role: Role,
    pub content: Vec<ContentBlock>,
    /// Quando a mensagem foi gravada.
    pub created_at: Timestamp,
}

#[cfg(test)]
mod tests {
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
            encrypted_content: "gAAAAABoaH_9vK3x1Wm/Lw+QzR8sT2pYc0dVn4uJ6eFgHiKaLbMcNdOe=="
                .to_owned(),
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
        assert_eq!(version, 4);
        assert!(json.starts_with(r#"{"blocks":[{"type":"text""#));
    }

    #[test]
    fn content_stored_at_v2_reads_its_signed_thinking_as_anthropic_and_the_rest_without_opaque_data()
     {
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

    /// Um bloco externo de cada tipo, com cada tipo de conteúdo e de seção de tool call.
    fn every_external_block() -> Vec<ContentBlock> {
        use crate::external::*;
        let content = vec![
            ExternalContent::Text {
                text: "Li o main.".to_owned(),
            },
            ExternalContent::Image {
                mime_type: "image/png".to_owned(),
                data: "iVBORw0KGgo=".to_owned(),
                uri: Some("file:///repo/tela.png".to_owned()),
            },
            ExternalContent::Audio {
                mime_type: "audio/wav".to_owned(),
                data: "UklGRg==".to_owned(),
            },
            ExternalContent::ResourceLink {
                uri: "file:///repo/src/main.rs".to_owned(),
                name: "main.rs".to_owned(),
                title: Some("O main".to_owned()),
                description: None,
                mime_type: Some("text/x-rust".to_owned()),
                size: Some(12),
            },
            ExternalContent::TextResource {
                uri: "file:///repo/src/lib.rs".to_owned(),
                mime_type: None,
                text: "pub mod a;".to_owned(),
            },
            ExternalContent::BlobResource {
                uri: "file:///repo/logo.bin".to_owned(),
                mime_type: Some("application/octet-stream".to_owned()),
                blob: "AAEC".to_owned(),
            },
        ];
        let card = ExternalToolCall {
            name: Some("Edit".to_owned()),
            title: Some("Editando o main".to_owned()),
            kind: ToolKind::Edit,
            status: ToolCallStatus::Completed,
            locations: vec![ToolCallLocation {
                path: "/repo/src/main.rs".to_owned(),
                line: None,
            }],
            raw_input: Some(serde_json::json!({ "file_path": "/repo/src/main.rs" })),
            raw_output: Some(serde_json::json!({ "ok": true })),
            sections: vec![
                ToolCallSection::Content(content[0].clone()),
                ToolCallSection::Diff(Diff {
                    changes: vec![
                        DiffChange::Add {
                            path: "/repo/a.rs".to_owned(),
                        },
                        DiffChange::Delete {
                            path: "/repo/b.rs".to_owned(),
                        },
                        DiffChange::Modify {
                            path: "/repo/c.rs".to_owned(),
                        },
                        DiffChange::Move {
                            old_path: "/repo/d.rs".to_owned(),
                            path: "/repo/e.rs".to_owned(),
                        },
                        DiffChange::Copy {
                            old_path: "/repo/f.rs".to_owned(),
                            path: "/repo/g.rs".to_owned(),
                        },
                    ],
                    patch: None,
                }),
                ToolCallSection::Terminal {
                    terminal_id: "term_1".to_owned(),
                },
                ToolCallSection::Subagent {
                    session_id: "sess_child".to_owned(),
                },
            ],
            ..ExternalToolCall::new("toolu_1")
        };
        let session = ExternalSession {
            title: Some("Ler o main".to_owned()),
            usage: Some(ContextUsage {
                used: 1_000,
                size: 200_000,
                cost: Some(Cost {
                    amount: serde_json::Number::from_f64(0.0125).unwrap(),
                    currency: "USD".to_owned(),
                }),
            }),
            commands: vec![Command {
                name: "review".to_owned(),
                description: "Revisa".to_owned(),
                input_hint: None,
            }],
            config_options: vec![
                ConfigOption {
                    config_id: "model".to_owned(),
                    name: "Modelo".to_owned(),
                    description: None,
                    category: Some(ConfigCategory::Model),
                    value: ConfigValue::Select {
                        current_value: "opus".to_owned(),
                        choices: ConfigChoices::Grouped(vec![ConfigGroup {
                            group_id: "claude".to_owned(),
                            name: "Claude".to_owned(),
                            choices: vec![ConfigChoice {
                                value: "opus".to_owned(),
                                name: "Opus".to_owned(),
                                description: None,
                            }],
                        }]),
                    },
                },
                ConfigOption {
                    config_id: "fast".to_owned(),
                    name: "Rápido".to_owned(),
                    description: Some("Responde antes".to_owned()),
                    category: None,
                    value: ConfigValue::Boolean {
                        current_value: true,
                    },
                },
            ],
            background: vec![
                BackgroundWork::Terminal {
                    terminal_id: "term_1".to_owned(),
                },
                BackgroundWork::ToolCall {
                    tool_call_id: "toolu_1".to_owned(),
                },
                BackgroundWork::Subagent {
                    session_id: "sess_child".to_owned(),
                },
            ],
        };
        [
            ExternalBlock::Message(ExternalMessage {
                kind: MessageKind::Thought,
                message_id: "m1".to_owned(),
                content: content.clone(),
            }),
            ExternalBlock::ToolCall(card),
            ExternalBlock::Terminal(ExternalTerminal {
                command: Some("cargo test".to_owned()),
                cwd: Some("/repo".to_owned()),
                output: b"ok \xff\xfe\n".to_vec(),
                exit_status: Some(TerminalExit {
                    exit_code: None,
                    signal: Some("SIGTERM".to_owned()),
                }),
                size: Some(TerminalSize { cols: 80, rows: 24 }),
                ..ExternalTerminal::new("term_1")
            }),
            ExternalBlock::Plan(Plan {
                plan_id: "p1".to_owned(),
                content: crate::external::PlanContent::Items {
                    entries: vec![PlanEntry {
                        content: "Ler o main".to_owned(),
                        priority: PlanPriority::High,
                        status: PlanStatus::Completed,
                    }],
                },
            }),
            ExternalBlock::Notice(Notice {
                severity: NoticeSeverity::Info,
                title: "Sessão retomada".to_owned(),
                description: None,
            }),
            ExternalBlock::Compaction(Compaction {
                compaction_id: "c1".to_owned(),
                status: CompactionStatus::Completed,
                summary: vec![content[0].clone()],
                error: None,
            }),
            ExternalBlock::Subagent(Subagent {
                title: Some("Revisor".to_owned()),
                state: Some(SessionState::RequiresAction),
                ..Subagent::new("sess_child")
            }),
            ExternalBlock::SessionMessage(SessionMessage {
                sender_session_id: Some("sess_child".to_owned()),
                content: vec![content[0].clone()],
                ..SessionMessage::new("sm1")
            }),
            ExternalBlock::Session(session),
        ]
        .into_iter()
        .map(ContentBlock::External)
        .collect()
    }

    #[test]
    fn every_kind_of_external_block_comes_back_the_same_through_storage() {
        let mut blocks = vec![ContentBlock::Text {
            text: "leia o main".to_owned(),
        }];
        blocks.extend(every_external_block());

        assert_eq!(stored_and_read(&blocks), blocks);
    }

    #[test]
    fn terminal_output_is_stored_as_base64_text_and_comes_back_byte_for_byte() {
        let blocks = [ContentBlock::External(ExternalBlock::Terminal(
            crate::external::ExternalTerminal {
                output: b"ok \xff\xfe\n".to_vec(),
                ..crate::external::ExternalTerminal::new("term_1")
            },
        ))];

        let (_, json) = encode(&MessageContent {
            blocks: blocks.to_vec(),
        })
        .unwrap();

        assert!(json.contains(r#""output":"b2sg//4K""#), "{json}");
        assert_eq!(stored_and_read(&blocks), blocks);
    }

    #[test]
    fn content_stored_at_v3_reads_at_the_current_version_with_the_same_blocks() {
        let v3 = r#"{"blocks":[{"type":"thinking","format":"plain","thinking":"vou ler"},{"type":"text","text":"li o main"}]}"#;

        let decoded = decode::<MessageContent>(3, v3).unwrap();

        assert_eq!(decoded.evolved_from, Some(3));
        assert_eq!(
            decoded.value.blocks,
            [
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: "vou ler".to_owned(),
                }),
                ContentBlock::Text {
                    text: "li o main".to_owned(),
                },
            ]
        );
        assert_eq!(encode(&decoded.value).unwrap(), (4, v3.to_owned()));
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
