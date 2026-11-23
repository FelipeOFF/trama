//! Roteiros da Chat Completions para o servidor local de teste.

use serde_json::{Value, json};
use trama_core::{Role, TokenUsage};
use trama_llm::custom::{CustomApi, CustomProvider};
use trama_llm::{CancellationToken, EventStream, Provider, Request, RetryPolicy};

use super::{TestServer, message};

pub const MODEL: &str = "qwen-9-coder";

/// Um provider custom em Chat Completions no servidor de teste, sem chave e sem retry.
pub fn provider(server: &TestServer) -> CustomProvider {
    CustomProvider::new("local", server.base_url(), CustomApi::ChatCompletions)
        .with_retry(RetryPolicy::never())
}

/// Um request de uma mensagem da pessoa, sem cancelamento.
pub fn ask(server: &TestServer, text: &str) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, text)], 1024);
    provider(server).stream(request, CancellationToken::new())
}

/// Um evento SSE com o JSON de um pedaço da resposta.
pub fn data(chunk: Value) -> String {
    format!("data: {chunk}\n\n")
}

/// O evento que fecha o stream.
pub fn done() -> String {
    "data: [DONE]\n\n".to_owned()
}

/// Um pedaço com o `delta` da escolha 0 e, quando há, o `finish_reason`.
pub fn chunk(delta: Value, finish_reason: Option<&str>) -> String {
    data(json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1_700_000_000,
        "model": MODEL,
        "choices": [{ "index": 0, "delta": delta, "finish_reason": finish_reason }]
    }))
}

/// O primeiro pedaço, só com o papel.
pub fn role() -> String {
    chunk(json!({ "role": "assistant", "content": "" }), None)
}

/// Um pedaço de texto.
pub fn content(text: &str) -> String {
    chunk(json!({ "content": text }), None)
}

/// O pedaço com o motivo de parada.
pub fn finish(reason: &str) -> String {
    chunk(json!({}), Some(reason))
}

/// O pedaço de uso, que vem sem escolhas com `include_usage`.
pub fn usage_chunk(prompt: u64, cached: u64, completion: u64) -> String {
    data(json!({
        "id": "chatcmpl-1", "object": "chat.completion.chunk", "created": 1_700_000_000,
        "model": MODEL, "choices": [],
        "usage": {
            "prompt_tokens": prompt, "completion_tokens": completion,
            "total_tokens": prompt + completion,
            "prompt_tokens_details": { "cached_tokens": cached }
        }
    }))
}

/// O primeiro pedaço de uma tool call, com o id e o nome.
pub fn call_start(index: usize, id: &str, name: &str) -> String {
    chunk(
        json!({ "tool_calls": [{
            "index": index, "id": id, "type": "function",
            "function": { "name": name, "arguments": "" }
        }] }),
        None,
    )
}

/// Um pedaço dos argumentos de uma tool call.
pub fn call_arguments(index: usize, piece: &str) -> String {
    chunk(
        json!({ "tool_calls": [{ "index": index, "function": { "arguments": piece } }] }),
        None,
    )
}

pub const fn usage(input: u64, output: u64, cache_read: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        cache_read,
        cache_write: 0,
        cache_write_split: None,
    }
}
