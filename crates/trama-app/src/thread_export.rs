//! What "Copy Options" copies of a thread (L32): its title, its content as markdown and its
//! content as JSON.

use serde_json::{Value, json};
use trama_core::Timestamp;
use trama_runtime::Transcript;

use crate::transcript::{Piece, pieces};

/// The conversation as markdown: each message of the person and each reply of the agent under a
/// heading, without the agent's thinking, actions and the notices the runtime adds for it.
pub fn content_markdown(transcript: &Transcript) -> String {
    let mut parts: Vec<(&'static str, String)> = Vec::new();
    for record in &transcript.turns {
        for piece in pieces(&record.messages) {
            let (role, text) = match piece {
                Piece::User(text) | Piece::Prompt { text, .. } => ("User", text),
                Piece::Text(text) => ("Assistant", text),
                _ => continue,
            };
            match parts.last_mut() {
                Some((last, said)) if *last == role => {
                    said.push_str("\n\n");
                    said.push_str(text.trim());
                }
                _ => parts.push((role, text.trim().to_owned())),
            }
        }
    }
    parts
        .into_iter()
        .map(|(role, text)| format!("## {role}\n\n{text}\n"))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The thread as JSON: its fields and its turns, each with the model and its messages as the
/// runtime records them.
pub fn content_json(transcript: &Transcript) -> String {
    let thread = &transcript.thread;
    let turns: Vec<Value> = transcript
        .turns
        .iter()
        .map(|record| {
            let turn = &record.turn;
            json!({
                "id": turn.id.to_string(),
                "index": turn.index,
                "model": format!("{}/{}", turn.model.provider_id, turn.model.model_id),
                "started_at": turn.started_at.as_millis(),
                "finished_at": turn.finished_at.map(Timestamp::as_millis),
                "messages": record.messages,
            })
        })
        .collect();
    let value = json!({
        "thread": {
            "id": thread.id.to_string(),
            "title": thread.title,
            "created_at": thread.created_at.as_millis(),
            "updated_at": thread.updated_at.as_millis(),
            "last_prompted_at": thread.last_prompted_at.map(Timestamp::as_millis),
        },
        "turns": turns,
    });
    serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string())
}
