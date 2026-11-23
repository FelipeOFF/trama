//! O transcript como o provider o lê: as mensagens dos turnos em ordem, com cada tool call
//! respondida logo depois da mensagem que a pediu.

use serde_json::{Value, json};
use trama_core::{ContentBlock, Message, MessageId, Role};

/// O resultado que o modelo lê de uma tool call sem saída, como a que um retry cancelou (H14).
pub const DID_NOT_COMPLETE: &str = "Tool call did not complete.";

/// As mensagens do transcript, em ordem, para o request.
///
/// A mensagem seguinte a uma resposta com tool calls traz primeiro os resultados delas, na ordem
/// das calls; uma call sem resultado gravado vira [`DID_NOT_COMPLETE`]. A mensagem que só guarda
/// avisos, de hook ou de mudança nas settings, fica de fora: o modelo não lê os avisos, e o
/// provider recusaria a mensagem vazia.
pub fn messages(messages: Vec<Message>, compacted_calls: &[String]) -> Vec<Message> {
    let mut messages = messages
        .into_iter()
        .filter(|message| !only_notices(message))
        .peekable();
    let mut projected = Vec::new();
    while let Some(message) = messages.next() {
        let calls = tool_calls(&message);
        if calls.is_empty() {
            projected.push(message);
            continue;
        }
        let next = messages.next_if(|next| next.role == Role::User);
        let answer = answered(&message, &calls, next, compacted_calls);
        projected.push(message);
        projected.push(answer);
    }
    projected
}

/// Se a mensagem só guarda avisos.
fn only_notices(message: &Message) -> bool {
    !message.content.is_empty()
        && message.content.iter().all(|block| {
            matches!(
                block,
                ContentBlock::Hook(_) | ContentBlock::Settings(_) | ContentBlock::Cache(_)
            )
        })
}

/// Os ids das tool calls de uma resposta do assistente, em ordem.
fn tool_calls(message: &Message) -> Vec<String> {
    if message.role != Role::Assistant {
        return Vec::new();
    }
    message
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, .. } => Some(id.clone()),
            _ => None,
        })
        .collect()
}

/// A mensagem que responde às calls: um resultado por call, na ordem delas, e depois o resto da
/// mensagem da pessoa que veio em seguida, se veio.
fn answered(
    asking: &Message,
    calls: &[String],
    next: Option<Message>,
    compacted_calls: &[String],
) -> Message {
    let mut answer = next.unwrap_or_else(|| Message {
        id: MessageId::new(),
        role: Role::User,
        content: Vec::new(),
        ..asking.clone()
    });
    let (mut results, rest): (Vec<_>, Vec<_>) = answer
        .content
        .into_iter()
        .partition(|block| matches!(block, ContentBlock::ToolResult { .. }));
    // A compactação pode preceder os resultados de calls emitidas no mesmo stream.
    let mut content: Vec<_> = results.iter().filter(|block| {
        matches!(block, ContentBlock::ToolResult { tool_use_id, .. } if compacted_calls.contains(tool_use_id))
    }).cloned().collect();
    content.extend(calls.iter().map(|id| take_result(&mut results, id)));
    content.extend(rest);
    answer.content = content;
    answer
}

fn take_result(results: &mut Vec<ContentBlock>, id: &str) -> ContentBlock {
    let found = results.iter().position(
        |block| matches!(block, ContentBlock::ToolResult { tool_use_id, .. } if tool_use_id == id),
    );
    found.map_or_else(
        || ContentBlock::ToolResult {
            tool_use_id: id.to_owned(),
            content: DID_NOT_COMPLETE.to_owned(),
            is_error: true,
        },
        |index| results.swap_remove(index),
    )
}

/// Troca o input de texto das chamadas de tool livre, como as do `apply_patch`, por um objeto com
/// o texto em `input`: um modelo sem tool call livre só lê input JSON (H12). Assim a thread segue
/// num modelo de outro provider.
pub fn freeform_as_json(messages: &mut [Message]) {
    for block in messages.iter_mut().flat_map(|message| &mut message.content) {
        if let ContentBlock::ToolUse { input, .. } = block
            && let Value::String(text) = input
        {
            *input = json!({ "input": std::mem::take(text) });
        }
    }
}
