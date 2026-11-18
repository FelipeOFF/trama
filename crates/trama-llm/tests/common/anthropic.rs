//! Roteiros da Messages API da Anthropic para o servidor local de teste.

use serde_json::{Value, json};
use trama_core::{ContentBlock, Role, TokenUsage};
use trama_llm::{
    Anthropic, CancellationToken, EventStream, Failure, Outcome, Provider, Request, RetryPolicy,
    StreamEnd, StreamEvent,
};

use super::{Reply, TestServer, message, sse};

pub const MODEL: &str = "claude-opus-5-5";

/// O provider sem retry: cada falha termina o stream. O retry tem os testes dele em
/// `anthropic_retry.rs`.
pub fn provider(server: &TestServer) -> Anthropic {
    Anthropic::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

/// Um request de uma mensagem da pessoa, sem cancelamento.
pub fn ask(server: &TestServer, text: &str) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, text)], 1024);
    provider(server).stream(request, CancellationToken::new())
}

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

/// O corpo de uma resposta de erro da Messages API.
pub fn api_error(status: u16, error_type: &str, message: &str) -> Reply {
    Reply::json(
        status,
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

/// O fim com falha de um stream, ou pânico se ele terminou de outro jeito.
pub fn failed(events: &[StreamEvent]) -> (&Failure, &StreamEnd) {
    match events.last() {
        Some(StreamEvent::End(end)) => match &end.outcome {
            Outcome::Failed(failure) => (failure, end),
            outcome => panic!("o stream terminou sem falha: {outcome:?}"),
        },
        _ => panic!("o stream não terminou com o fim: {events:?}"),
    }
}

pub fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}
