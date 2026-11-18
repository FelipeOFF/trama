//! O corpo do request no `generateContent`.

use std::collections::HashMap;

use serde_json::{Value, json};
use trama_core::{ContentBlock, Reasoning, Role};

use crate::{Request, Thinking, ToolChoice};

/// O corpo do request.
///
/// As mensagens de sistema do transcript entram no `systemInstruction`, depois do system prompt
/// e na ordem em que aparecem, como na Anthropic.
pub(super) fn body(request: &Request) -> Value {
    // O `functionResponse` leva o nome da função, que o tool result não guarda.
    let names: HashMap<&str, &str> = request
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    let mut system: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let mut contents = Vec::new();
    for message in &request.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "model",
            Role::System => {
                system.extend(message.content.iter().filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                }));
                continue;
            }
        };
        contents.push(json!({ "role": role, "parts": parts(&message.content, &names) }));
    }
    let mut body = json!({
        "contents": contents,
        "generationConfig": { "maxOutputTokens": request.max_output_tokens },
    });
    if !system.is_empty() {
        body["systemInstruction"] = json!({ "parts": [{ "text": system.join("\n\n") }] });
    }
    // Com thinking, o request pede os resumos do pensamento, que o stream mostra.
    let thinking = match request.thinking {
        Thinking::Off => None,
        Thinking::Budget { tokens } => {
            Some(json!({ "includeThoughts": true, "thinkingBudget": tokens }))
        }
        Thinking::Adaptive { effort: None } => Some(json!({ "includeThoughts": true })),
        Thinking::Adaptive {
            effort: Some(effort),
        } => Some(json!({
            "includeThoughts": true,
            "thinkingLevel": effort.as_str().to_ascii_uppercase(),
        })),
    };
    if let Some(thinking) = thinking {
        body["generationConfig"]["thinkingConfig"] = thinking;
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
///
/// O tool result vira um `functionResponse` com o nome da chamada que ele responde, e o conteúdo
/// vai em `output`, ou em `error` quando a tool falhou. Sem a chamada no transcript, ele não vai:
/// a API recusa a resposta sem a chamada.
fn parts(blocks: &[ContentBlock], names: &HashMap<&str, &str>) -> Vec<Value> {
    let mut parts = Vec::new();
    // A assinatura que espera o bloco da mesma parte.
    let mut pending: Option<&str> = None;
    for block in blocks {
        // Só uma parte de texto ou de chamada recebe a assinatura que veio antes dela.
        let (mut part, signable) = match block {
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
            }) => (
                json!({ "text": thinking, "thought": true, "thoughtSignature": signature }),
                false,
            ),
            ContentBlock::Thinking(_) => continue,
            ContentBlock::Text { text } => (json!({ "text": text }), true),
            ContentBlock::ToolUse { id, name, input } => (
                json!({ "functionCall": { "id": id, "name": name, "args": input } }),
                true,
            ),
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } => {
                let Some(name) = names.get(tool_use_id.as_str()) else {
                    continue;
                };
                let key = if *is_error { "error" } else { "output" };
                let response = json!({
                    "functionResponse": {
                        "id": tool_use_id,
                        "name": name,
                        "response": { key: content },
                    }
                });
                (response, false)
            }
        };
        match pending.take() {
            Some(signature) if signable => part["thoughtSignature"] = json!(signature),
            Some(alone) => parts.push(signed_empty_text(alone)),
            None => {}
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
