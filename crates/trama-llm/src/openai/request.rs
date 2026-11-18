//! O corpo do request na Responses API, o mesmo no SSE e no WebSocket (F23).

use serde_json::{Value, json};
use trama_core::external;
use trama_core::{ContentBlock, Reasoning, Role};

use crate::{Effort, Request, Thinking};

/// Qual backend da Responses recebe o corpo.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Dialect {
    /// A API da OpenAI e os serviços compatíveis.
    #[default]
    Api,
    /// O backend do Codex, do ChatGPT por assinatura: exige `instructions` e recusa
    /// `max_output_tokens`, como o Codex CLI e a referência mandam.
    Codex,
    /// A Responses do Copilot: o raciocínio pede o resumo detalhado e, sem esforço, o `medium`,
    /// como na referência.
    Copilot,
}

/// O corpo do request: sem guardar a resposta na OpenAI (`store: false`) e pedindo o raciocínio
/// cifrado, que volta no request seguinte.
///
/// O system prompt e as mensagens de sistema do transcript vão nas `instructions`, nessa ordem.
pub(super) fn body(request: &Request, dialect: Dialect) -> Value {
    let mut instructions: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let mut input = Vec::new();
    for message in &request.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => {
                instructions.extend(message.content.iter().filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                }));
                continue;
            }
        };
        input.extend(
            external::as_text(&message.content)
                .iter()
                .filter_map(|block| item(role, block)),
        );
    }
    let mut body = json!({
        "model": request.model,
        "input": input,
        "max_output_tokens": request.max_output_tokens,
        "stream": true,
        "store": false,
        "include": ["reasoning.encrypted_content"],
    });
    if !instructions.is_empty() || dialect == Dialect::Codex {
        body["instructions"] = Value::String(instructions.join("\n\n"));
    }
    if dialect == Dialect::Codex
        && let Value::Object(fields) = &mut body
    {
        fields.remove("max_output_tokens");
    }
    // A Responses não tem orçamento de tokens de raciocínio: o pedido de raciocínio leva só o
    // esforço, quando há um, e o resumo, que é o que o stream mostra.
    if let Some(reasoning) = reasoning(request.thinking, dialect) {
        body["reasoning"] = reasoning;
    }
    // Como na Messages, o `tool_choice` só vai com as tools.
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "name": tool.name,
                    "description": tool.description,
                    "parameters": tool.input_schema,
                    "strict": false,
                })
            })
            .collect();
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = Value::String(request.tool_choice.as_str().to_owned());
    }
    body
}

/// O pedido de raciocínio, ou `None` quando o request não fala de raciocínio.
fn reasoning(thinking: Thinking, dialect: Dialect) -> Option<Value> {
    let effort = match thinking {
        Thinking::Unrequested => return None,
        Thinking::Disabled => return Some(json!({ "effort": "none" })),
        Thinking::Budget { .. } => None,
        Thinking::Adaptive { effort } => effort,
    };
    Some(match (dialect, effort) {
        (Dialect::Copilot, effort) => json!({
            "effort": effort.map_or("medium", Effort::as_str),
            "summary": "detailed",
        }),
        (_, Some(effort)) => json!({ "effort": effort.as_str(), "summary": "auto" }),
        (_, None) => json!({ "summary": "auto" }),
    })
}

/// Um bloco do transcript como item do `input`.
///
/// Raciocínio sem o dado cifrado da Responses (de outra API, ou sem `encrypted_content`) não
/// volta: a API não tem o que fazer com ele.
fn item(role: &str, block: &ContentBlock) -> Option<Value> {
    let item = match block {
        ContentBlock::Text { text } => json!({ "type": "message", "role": role, "content": text }),
        ContentBlock::Thinking(Reasoning::Responses {
            id,
            encrypted_content,
            summary,
        }) => {
            let summary: Vec<Value> = summary
                .iter()
                .map(|text| json!({ "type": "summary_text", "text": text }))
                .collect();
            json!({
                "type": "reasoning",
                "id": id,
                "encrypted_content": encrypted_content,
                "summary": summary,
            })
        }
        ContentBlock::Thinking(
            Reasoning::Plain { .. }
            | Reasoning::Anthropic { .. }
            | Reasoning::AnthropicRedacted { .. }
            | Reasoning::Gemini { .. },
        ) => return None,
        ContentBlock::ToolUse { id, name, input } => json!({
            "type": "function_call",
            "call_id": id,
            "name": name,
            "arguments": input.to_string(),
        }),
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } => json!({ "type": "function_call_output", "call_id": tool_use_id, "output": content }),
        // O conteúdo externo já virou texto em `external::as_text`.
        ContentBlock::External(_) => return None,
    };
    Some(item)
}
