//! O corpo do request na Chat Completions.

use crate::api_request::{ApiBlock as ContentBlock, ApiRequest, data_url};
use serde_json::{Value, json};
use trama_core::Role;

use crate::Thinking;

/// O que o corpo leva além do request, pelo que o serviço aceita.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct BodyOptions {
    /// O orçamento de raciocínio do request vai em `thinking_budget`, como no Copilot.
    pub thinking_budget: bool,
    /// A política de cache do request põe os marcadores ([`mark_cache`]), como no `OpenRouter`.
    pub cache_markers: bool,
}

/// O corpo do request, em stream e pedindo o uso no fim (`include_usage`).
///
/// O system prompt e as mensagens de sistema do transcript vão numa mensagem `system` no começo,
/// nessa ordem. O raciocínio não volta: os serviços compatíveis não têm um formato comum para ele.
/// As [`BodyOptions`] do serviço decidem o orçamento de raciocínio e os marcadores de cache.
pub(super) fn body(request: &ApiRequest, options: BodyOptions) -> Value {
    let BodyOptions {
        thinking_budget,
        cache_markers,
    } = options;
    let mut system: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let mut messages = Vec::new();
    for message in &request.messages {
        match message.role {
            Role::System => system.extend(texts(&message.content)),
            Role::User => user(&message.content, &mut messages),
            Role::Assistant => messages.extend(assistant(&message.content)),
        }
    }
    if !system.is_empty() {
        messages.insert(
            0,
            json!({ "role": "system", "content": system.join("\n\n") }),
        );
    }
    if cache_markers && let Some(cache) = request.prompt_cache {
        mark_cache(&mut messages, &cache.marker());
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

/// Põe o `cache_control` no system e na última mensagem com texto, como o `OpenRouter` aceita
/// (J14): o texto vira uma parte de conteúdo com o marcador. O system guarda o prefixo que não
/// muda, e a última mensagem, o da conversa inteira.
fn mark_cache(messages: &mut [Value], marker: &Value) {
    let system = match messages.first() {
        Some(first) if first["role"] == "system" => Some(0),
        _ => None,
    };
    let last = messages
        .iter()
        .rposition(|message| message["role"] != "system" && message["content"].is_string());
    for index in system.into_iter().chain(last) {
        let content = &mut messages[index]["content"];
        let text = content.take();
        *content = json!([{ "type": "text", "text": text, "cache_control": marker }]);
    }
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
    let has_image = content
        .iter()
        .any(|block| matches!(block, ContentBlock::Image { .. }));
    if has_image {
        messages.push(json!({ "role": "user", "content": parts(content) }));
        return;
    }
    let text = joined(content);
    if !text.is_empty() {
        messages.push(json!({ "role": "user", "content": text }));
    }
}

/// The text and the images of a message of the person, as content parts in order.
fn parts(content: &[ContentBlock]) -> Vec<Value> {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(json!({ "type": "text", "text": text })),
            ContentBlock::Image { media_type, data } => Some(json!({
                "type": "image_url",
                "image_url": { "url": data_url(media_type, data) },
            })),
            _ => None,
        })
        .collect()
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
