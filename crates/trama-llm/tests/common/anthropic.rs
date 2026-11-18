//! Roteiros SSE da Messages API para os testes do adapter da Anthropic.

use serde_json::{Value, json};
use trama_core::TokenUsage;

use super::sse;

pub const MODEL: &str = "claude-opus-5-5";

/// O `message_start` com o id e os tokens de entrada; a saída começa em 1.
pub fn message_start(id: &str, input_tokens: u64) -> String {
    sse(
        "message_start",
        json!({
            "type": "message_start",
            "message": {
                "id": id, "type": "message", "role": "assistant", "content": [], "model": MODEL,
                "stop_reason": null, "stop_sequence": null,
                "usage": { "input_tokens": input_tokens, "output_tokens": 1 }
            }
        }),
    )
}

/// Um bloco de texto inteiro: o início, um delta por pedaço e o fim.
pub fn text_block(index: usize, pieces: &[&str]) -> String {
    let mut body = block_start(index, json!({ "type": "text", "text": "" }));
    for piece in pieces {
        body += &delta(index, json!({ "type": "text_delta", "text": piece }));
    }
    body + &block_stop(index)
}

pub fn block_start(index: usize, block: Value) -> String {
    sse(
        "content_block_start",
        json!({ "type": "content_block_start", "index": index, "content_block": block }),
    )
}

pub fn delta(index: usize, delta: Value) -> String {
    sse(
        "content_block_delta",
        json!({ "type": "content_block_delta", "index": index, "delta": delta }),
    )
}

pub fn block_stop(index: usize) -> String {
    sse(
        "content_block_stop",
        json!({ "type": "content_block_stop", "index": index }),
    )
}

/// O `message_delta` com o motivo de parada e os tokens de saída, e o `message_stop`.
pub fn message_end(stop_reason: &str, output_tokens: u64) -> String {
    sse(
        "message_delta",
        json!({
            "type": "message_delta",
            "delta": { "stop_reason": stop_reason, "stop_sequence": null },
            "usage": { "output_tokens": output_tokens }
        }),
    ) + &sse("message_stop", json!({ "type": "message_stop" }))
}

/// O evento `error` no meio do stream.
pub fn error_event(error_type: &str, message: &str) -> String {
    sse(
        "error",
        json!({ "type": "error", "error": { "type": error_type, "message": message } }),
    )
}

pub fn usage(input: u64, output: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        ..TokenUsage::default()
    }
}
