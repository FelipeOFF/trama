//! O corpo do request no `generateContent`.

use serde_json::{Value, json};
use trama_core::{ContentBlock, Reasoning, Role};

use crate::{Request, ToolChoice};

/// O corpo do request.
pub(super) fn body(request: &Request) -> Value {
    let contents: Vec<Value> = request
        .messages
        .iter()
        .map(|message| {
            let role = match message.role {
                Role::Assistant => "model",
                Role::User | Role::System => "user",
            };
            json!({ "role": role, "parts": parts(&message.content) })
        })
        .collect();
    let mut body = json!({
        "contents": contents,
        "generationConfig": { "maxOutputTokens": request.max_output_tokens },
    });
    if let Some(system) = &request.system {
        body["systemInstruction"] = json!({ "parts": [{ "text": system }] });
    }
    if !request.tools.is_empty() {
        let declarations: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "parametersJsonSchema": tool.input_schema,
                })
            })
            .collect();
        body["tools"] = json!([{ "functionDeclarations": declarations }]);
        let mode = match request.tool_choice {
            ToolChoice::Auto => "AUTO",
            ToolChoice::None => "NONE",
        };
        body["toolConfig"] = json!({ "functionCallingConfig": { "mode": mode } });
    }
    body
}

/// As partes de uma mensagem.
///
/// Um [`Reasoning::Gemini`] com texto é uma parte de pensamento com a assinatura dela. Sem texto,
/// a assinatura veio na parte do bloco seguinte e volta nela; sem bloco seguinte de texto ou de
/// chamada, veio numa parte de texto vazio e volta numa igual. O raciocínio de outra API, ou sem
/// assinatura, não volta.
fn parts(blocks: &[ContentBlock]) -> Vec<Value> {
    let mut parts = Vec::new();
    // A assinatura que espera o bloco da mesma parte.
    let mut pending: Option<&str> = None;
    for block in blocks {
        let mut part = match block {
            ContentBlock::Thinking(Reasoning::Gemini {
                thinking,
                signature,
            }) if thinking.is_empty() => {
                if let Some(alone) = pending.replace(signature) {
                    parts.push(signed_empty_text(alone));
                }
                continue;
            }
            ContentBlock::Thinking(Reasoning::Gemini {
                thinking,
                signature,
            }) => {
                json!({ "text": thinking, "thought": true, "thoughtSignature": signature })
            }
            ContentBlock::Thinking(_) => continue,
            ContentBlock::Text { text } => json!({ "text": text }),
            ContentBlock::ToolUse { id, name, input } => {
                json!({ "functionCall": { "id": id, "name": name, "args": input } })
            }
            ContentBlock::ToolResult { .. } => continue,
        };
        if let Some(signature) = pending.take() {
            if part.get("thought").is_some() {
                parts.push(signed_empty_text(signature));
            } else {
                part["thoughtSignature"] = Value::String(signature.to_owned());
            }
        }
        parts.push(part);
    }
    if let Some(alone) = pending {
        parts.push(signed_empty_text(alone));
    }
    parts
}

/// A parte de texto vazio em que uma assinatura chegou sozinha.
fn signed_empty_text(signature: &str) -> Value {
    json!({ "text": "", "thoughtSignature": signature })
}
