//! O `PostToolBatch` do turno de provider (I17, I53 do grill do M4b).
//!
//! Ele dispara uma vez por rodada com tools, depois que todas terminam e antes do request
//! seguinte, com cada chamada da rodada como o modelo a recebe: o nome e o input como o hook os vê
//! (I04) e o resultado em texto. O contexto dos hooks entra numa mensagem `user` antes do request;
//! um bloqueio, ou um `continue: false`, encerra o turno sem outro request, e o motivo fica nos
//! avisos.

use std::collections::HashMap;

use serde_json::{Map, Value, json};
use trama_core::{ContentBlock, HookEvent, Message, Role, StopReason, TurnState};
use trama_extensions::tool_names;
use trama_hooks::Firing;

use crate::RuntimeError;
use crate::hooks::reminder;
use crate::round::TurnContext;
use crate::transcript;
use crate::turn_end::{append, declares};

/// Dispara o `PostToolBatch` da rodada com tools que terminou e devolve o estado em que o turno
/// fecha quando um hook o encerra.
pub async fn fire(context: &TurnContext) -> Result<Option<TurnState>, RuntimeError> {
    if !declares(&context.hooks, HookEvent::PostToolBatch) {
        return Ok(None);
    }
    let Some(hooks) = context.turn_hooks() else {
        return Ok(None);
    };
    transcript::sync(&context.inner, context.turn.thread_id).await;
    let mut fields = Map::new();
    fields.insert("tool_calls".to_owned(), Value::Array(calls(context).await?));
    let firing = Firing {
        event: HookEvent::PostToolBatch,
        subject: None,
        aliases: Vec::new(),
        fields,
    };
    let outcome = hooks.fire(&firing, &context.cancel).await;
    let ends = outcome.refusal.is_some() || outcome.halt.is_some();
    let reminders: Vec<String> = if ends {
        Vec::new()
    } else {
        outcome
            .context
            .iter()
            .map(|text| reminder(HookEvent::PostToolBatch, text))
            .collect()
    };
    let content: Vec<ContentBlock> = (!reminders.is_empty())
        .then(|| ContentBlock::Text {
            text: reminders.join("\n"),
        })
        .into_iter()
        .chain(outcome.notices.into_iter().map(ContentBlock::Hook))
        .collect();
    if !content.is_empty() {
        append(context, Role::User, content).await?;
    }
    Ok(ends.then_some(TurnState::Completed {
        stop: StopReason::ToolUse,
    }))
}

/// As chamadas da última resposta do turno que pediu tools, com o resultado de cada uma.
async fn calls(context: &TurnContext) -> Result<Vec<Value>, RuntimeError> {
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let transcript = context
        .inner
        .db
        .run(move |db| db.load_transcript(thread))
        .await?;
    let messages: Vec<&Message> = transcript
        .turns
        .iter()
        .filter(|record| record.turn.id == turn)
        .flat_map(|record| &record.messages)
        .collect();
    let Some(asked) = messages.iter().rposition(|message| {
        message.role == Role::Assistant
            && message
                .content
                .iter()
                .any(|block| matches!(block, ContentBlock::ToolUse { .. }))
    }) else {
        return Ok(Vec::new());
    };
    let results: HashMap<&str, &str> = messages[asked + 1..]
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                ..
            } => Some((tool_use_id.as_str(), content.as_str())),
            _ => None,
        })
        .collect();
    Ok(messages[asked]
        .content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, input } => Some(json!({
                "tool_name": tool_names::hook_name(name, input),
                "tool_input": tool_names::hook_input(name, input, &context.root),
                "tool_use_id": id,
                "tool_response": results.get(id.as_str()),
            })),
            _ => None,
        })
        .collect())
}
