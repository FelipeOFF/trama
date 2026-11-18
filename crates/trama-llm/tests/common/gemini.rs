//! Roteiros do `streamGenerateContent` do Gemini para o servidor local de teste.

use serde_json::{Value, json};
use trama_core::{Role, TokenUsage};
use trama_llm::{CancellationToken, EventStream, Gemini, Provider, Request, RetryPolicy};

use super::{Reply, TestServer, message};

pub const MODEL: &str = "gemini-3.1-pro-preview";

/// O provider sem retry: cada falha termina o stream.
pub fn provider(server: &TestServer) -> Gemini {
    Gemini::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

/// Um request de uma mensagem da pessoa, sem cancelamento.
pub fn ask(server: &TestServer, text: &str) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, text)], 1024);
    provider(server).stream(request, CancellationToken::new())
}

/// Um evento SSE do stream: só `data:`, com o JSON de um `GenerateContentResponse`, terminado
/// em `\r\n\r\n` como na API.
pub fn chunk(response: Value) -> String {
    format!("data: {response}\r\n\r\n")
}

/// Um pedaço da resposta com estas partes, sem motivo de parada nem uso.
pub fn parts(response_id: &str, parts: Value) -> String {
    chunk(json!({
        "candidates": [{ "content": { "role": "model", "parts": parts }, "index": 0 }],
        "modelVersion": MODEL,
        "responseId": response_id,
    }))
}

/// O último pedaço da resposta: as partes, o motivo de parada e o uso.
pub fn last(response_id: &str, parts: Value, finish_reason: &str, usage: Value) -> String {
    chunk(json!({
        "candidates": [{
            "content": { "role": "model", "parts": parts },
            "finishReason": finish_reason,
            "index": 0
        }],
        "usageMetadata": usage,
        "modelVersion": MODEL,
        "responseId": response_id,
    }))
}

/// O `usageMetadata` com os tokens do prompt e da resposta.
pub fn usage_metadata(prompt: u64, candidates: u64) -> Value {
    json!({
        "promptTokenCount": prompt,
        "candidatesTokenCount": candidates,
        "totalTokenCount": prompt + candidates,
    })
}

pub fn usage(input: u64, output: u64) -> TokenUsage {
    TokenUsage {
        input,
        output,
        ..TokenUsage::default()
    }
}

/// O corpo de uma resposta de erro do Gemini, no formato `google.rpc.Status`.
pub fn api_error(code: u16, status: &str, message: &str) -> Reply {
    Reply::json(
        code,
        json!({ "error": { "code": code, "message": message, "status": status } }),
    )
}
