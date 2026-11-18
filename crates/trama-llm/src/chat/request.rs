//! O corpo do request na Chat Completions.

use serde_json::{Value, json};
use trama_core::external;
use trama_core::{ContentBlock, Role};

use crate::{Request, Thinking};

/// O corpo do request, em stream e pedindo o uso no fim (`include_usage`).
///
/// O system prompt e as mensagens de sistema do transcript vão numa mensagem `system` no começo,
/// nessa ordem. O raciocínio não volta: os serviços compatíveis não têm um formato comum para ele.
/// Com `thinking_budget`, o orçamento de raciocínio do request vai em `thinking_budget`, como no
/// Copilot.
pub(super) fn body(request: &Request, thinking_budget: bool) -> Value {
    let mut system: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let mut messages = Vec::new();
    for message in &request.messages {
        match message.role {
            Role::System => system.extend(texts(&message.content)),
            Role::User => user(&external::as_text(&message.content), &mut messages),
            Role::Assistant => messages.extend(assistant(&external::as_text(&message.content))),
        }
    }
    if !system.is_empty() {
        messages.insert(
            0,
            json!({ "role": "system", "content": system.join("\n\n") }),
        );
    }
    let mut body = json!({
        "model": request.model,
        "messages": messages,
        "max_tokens": request.max_output_tokens,
        "stream": true,
        "stream_options": { "include_usage": true },
    });
    if thinking_budget && let Thinking::Budget { tokens } = request.thinking {
        body["thinking_budget"] = json!(tokens);
    }
    // Como nas outras APIs, o `tool_choice` só vai com as tools.
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "type": "function",
                    "function": {
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.input_schema,
                    },
                })
            })
            .collect();
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = Value::String(request.tool_choice.as_str().to_owned());
    }
    body
}

/// Uma mensagem da pessoa: os tool results primeiro, cada um numa mensagem `tool`, porque eles
/// precisam vir logo depois das chamadas; depois o texto.
fn user(content: &[ContentBlock], messages: &mut Vec<Value>) {
    for block in content {
        if let ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } = block
        {
            messages
                .push(json!({ "role": "tool", "tool_call_id": tool_use_id, "content": content }));
        }
    }
    let text = joined(content);
    if !text.is_empty() {
        messages.push(json!({ "role": "user", "content": text }));
    }
}

/// Uma mensagem do modelo: o texto e as tool calls. Sem nenhum dos dois, não vai.
fn assistant(content: &[ContentBlock]) -> Option<Value> {
    let calls: Vec<Value> = content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => Some(json!({
                "id": id,
                "type": "function",
                "function": { "name": name, "arguments": input.to_string() },
            })),
            _ => None,
        })
        .collect();
    let text = joined(content);
    let mut message = match (text.is_empty(), calls.is_empty()) {
        (true, true) => return None,
        // Só com tool calls, o texto vai `null`, como a API pede.
        (true, false) => json!({ "role": "assistant", "content": null }),
        (false, _) => json!({ "role": "assistant", "content": text }),
    };
    if !calls.is_empty() {
        message["tool_calls"] = Value::Array(calls);
    }
    Some(message)
}

/// Os textos da mensagem, unidos por um parágrafo.
fn joined(content: &[ContentBlock]) -> String {
    texts(content).collect::<Vec<_>>().join("\n\n")
}

/// Os textos da mensagem, em ordem.
fn texts(content: &[ContentBlock]) -> impl Iterator<Item = &str> {
    content.iter().filter_map(|block| match block {
        ContentBlock::Text { text } => Some(text.as_str()),
        _ => None,
    })
}
