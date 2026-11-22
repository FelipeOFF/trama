//! Roteiros da Responses API da `OpenAI` para o servidor local de teste.

use serde_json::{Value, json};
use trama_core::{Role, ThreadId, TokenUsage};
use trama_llm::{CancellationToken, EventStream, OpenAi, Provider, Request, RetryPolicy};

use super::{Reply, TestServer, message, sse};

pub const MODEL: &str = "gpt-6-astra";

/// O provider sem retry: cada falha termina o stream. O catálogo do `ChatGPT` fica no mesmo
/// servidor; os testes do catálogo põem o backend do `ChatGPT` num servidor próprio.
pub fn provider(server: &TestServer) -> OpenAi {
    OpenAi::new("chave-de-teste")
        .with_base_url(server.base_url())
        .with_catalog_url(server.base_url())
        .with_retry(RetryPolicy::never())
}

/// O provider sem retry, com a API em `api` e o backend do `ChatGPT` em `chatgpt`.
pub fn with_catalog(api: &TestServer, chatgpt: &TestServer) -> OpenAi {
    provider(api).with_catalog_url(chatgpt.base_url())
}

/// A listagem `/models` da API com estes ids.
pub fn listing(ids: &[&str]) -> Reply {
    let data: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "id": id, "object": "model", "created": 1_780_000_000, "owned_by": "openai" }))
        .collect();
    Reply::json(200, json!({ "object": "list", "data": data }))
}

/// O catálogo de modelos do backend do `ChatGPT` com estes modelos.
pub fn catalog(models: Vec<Value>) -> Reply {
    Reply::json(200, json!({ "models": models }))
}

/// Um modelo do catálogo do `ChatGPT`, visível e aceito na API, com os níveis de raciocínio, o
/// padrão e a janela de contexto.
pub fn catalog_model(slug: &str, levels: &[&str], default: Option<&str>, context: u64) -> Value {
    let levels: Vec<Value> = levels
        .iter()
        .map(|level| json!({ "effort": level, "description": format!("Esforço {level}") }))
        .collect();
    json!({
        "slug": slug, "display_name": format!("Nome de {slug}"), "description": "Um modelo",
        "default_reasoning_level": default, "supported_reasoning_levels": levels,
        "shell_type": "shell_command", "visibility": "list", "supported_in_api": true,
        "priority": 1, "context_window": context, "input_modalities": ["text", "image"]
    })
}

/// O provider sem retry, com o WebSocket no servidor de teste e sem variável de ambiente que o
/// desligue.
pub fn websocket_provider(server: &TestServer) -> OpenAi {
    provider(server)
        .with_websocket_url(server.ws_url("/responses"))
        .with_env(|_| None)
}

/// Um request de uma mensagem da pessoa na thread.
pub fn in_thread(thread: ThreadId, text: &str) -> Request {
    let mut request = Request::new(MODEL, vec![message(Role::User, text)], 1024);
    request.thread = Some(thread);
    request
}

/// Um request de uma mensagem da pessoa, sem cancelamento.
pub fn ask(server: &TestServer, text: &str) -> EventStream {
    let request = Request::new(MODEL, vec![message(Role::User, text)], 1024);
    provider(server).stream(request, CancellationToken::new())
}

/// Um evento SSE da Responses API, com o nome igual ao `type` do JSON.
pub fn event(data: Value) -> String {
    let name = data["type"].as_str().expect("evento sem type").to_owned();
    sse(&name, data)
}

/// Uma resposta da API com `status`, a saída e o uso.
pub fn response(id: &str, status: &str, output: Value, usage: Value) -> Value {
    json!({
        "id": id, "object": "response", "status": status, "model": MODEL,
        "error": null, "incomplete_details": null, "output": output, "usage": usage,
        "store": false
    })
}

pub fn created(id: &str) -> String {
    event(json!({
        "type": "response.created",
        "response": response(id, "in_progress", json!([]), Value::Null),
        "sequence_number": 0
    }))
}

/// O `response.completed` com a saída e o uso.
pub fn completed(id: &str, output: Value, usage: Value) -> String {
    event(json!({
        "type": "response.completed",
        "response": response(id, "completed", output, usage),
        "sequence_number": 99
    }))
}

/// O `response.incomplete` com o motivo, quando há um.
pub fn incomplete(id: &str, reason: Option<&str>, output: Value) -> String {
    let mut body = response(id, "incomplete", output, usage_json(5, 0, 7));
    body["incomplete_details"] = match reason {
        Some(reason) => json!({ "reason": reason }),
        None => Value::Null,
    };
    event(json!({ "type": "response.incomplete", "response": body, "sequence_number": 99 }))
}

/// O uso como a API manda: a entrada inclui os tokens lidos do cache.
pub fn usage_json(input: u64, cached: u64, output: u64) -> Value {
    json!({
        "input_tokens": input,
        "input_tokens_details": { "cached_tokens": cached, "cache_write_tokens": 0 },
        "output_tokens": output,
        "output_tokens_details": { "reasoning_tokens": 0 },
        "total_tokens": input + output
    })
}

/// Um item `message` com o texto, como sai no fim.
pub fn message_json(id: &str, text: &str) -> Value {
    json!({
        "id": id, "type": "message", "status": "completed", "role": "assistant",
        "content": [{ "type": "output_text", "text": text, "annotations": [] }]
    })
}

/// Um item `message` com uma recusa, como sai no fim.
pub fn refusal_json(id: &str, refusal: &str) -> Value {
    json!({
        "id": id, "type": "message", "status": "completed", "role": "assistant",
        "content": [{ "type": "refusal", "refusal": refusal }]
    })
}

/// O item `message` inteiro no stream: aberto, os pedaços de texto e fechado.
pub fn message_item(output_index: usize, id: &str, pieces: &[&str]) -> String {
    let mut body = event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": { "id": id, "type": "message", "status": "in_progress", "role": "assistant", "content": [] }
    }));
    body += &event(json!({
        "type": "response.content_part.added",
        "item_id": id, "output_index": output_index, "content_index": 0,
        "part": { "type": "output_text", "text": "", "annotations": [] }
    }));
    for piece in pieces {
        body += &event(json!({
            "type": "response.output_text.delta",
            "item_id": id, "output_index": output_index, "content_index": 0, "delta": piece
        }));
    }
    let whole: String = pieces.concat();
    body += &event(json!({
        "type": "response.output_text.done",
        "item_id": id, "output_index": output_index, "content_index": 0, "text": whole
    }));
    body + &event(json!({
        "type": "response.output_item.done",
        "output_index": output_index,
        "item": message_json(id, &whole)
    }))
}

/// Um item `reasoning` como sai no fim: o resumo, uma parte por texto, e o raciocínio cifrado.
pub fn reasoning_json(id: &str, summary: &[&str], encrypted: Option<&str>) -> Value {
    let summary: Vec<Value> = summary
        .iter()
        .map(|text| json!({ "type": "summary_text", "text": text }))
        .collect();
    json!({
        "id": id, "type": "reasoning", "status": "completed", "summary": summary,
        "encrypted_content": encrypted
    })
}

/// O item `reasoning` inteiro no stream: aberto, as partes do resumo aos pedaços e fechado com o
/// raciocínio cifrado.
pub fn reasoning_item(
    output_index: usize,
    id: &str,
    parts: &[&[&str]],
    encrypted: Option<&str>,
) -> String {
    let mut body = event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": { "id": id, "type": "reasoning", "summary": [], "encrypted_content": null }
    }));
    let mut summary = Vec::new();
    for (summary_index, pieces) in parts.iter().enumerate() {
        body += &event(json!({
            "type": "response.reasoning_summary_part.added",
            "item_id": id, "output_index": output_index, "summary_index": summary_index,
            "part": { "type": "summary_text", "text": "" }
        }));
        for piece in *pieces {
            body += &event(json!({
                "type": "response.reasoning_summary_text.delta",
                "item_id": id, "output_index": output_index, "summary_index": summary_index,
                "delta": piece
            }));
        }
        let whole: String = pieces.concat();
        body += &event(json!({
            "type": "response.reasoning_summary_part.done",
            "item_id": id, "output_index": output_index, "summary_index": summary_index,
            "part": { "type": "summary_text", "text": whole }
        }));
        summary.push(whole);
    }
    let summary: Vec<&str> = summary.iter().map(String::as_str).collect();
    body + &event(json!({
        "type": "response.output_item.done",
        "output_index": output_index,
        "item": reasoning_json(id, &summary, encrypted)
    }))
}

/// Um item `function_call` como sai no fim.
pub fn function_call_json(id: &str, call_id: &str, name: &str, arguments: &str) -> Value {
    json!({
        "id": id, "type": "function_call", "status": "completed", "call_id": call_id,
        "name": name, "arguments": arguments
    })
}

/// O item `function_call` inteiro no stream: aberto, os argumentos aos pedaços e fechado.
pub fn function_call_item(
    output_index: usize,
    call_id: &str,
    name: &str,
    pieces: &[&str],
) -> String {
    let id = format!("fc_{call_id}");
    let mut body = event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": {
            "id": id, "type": "function_call", "status": "in_progress", "call_id": call_id,
            "name": name, "arguments": ""
        }
    }));
    for piece in pieces {
        body += &event(json!({
            "type": "response.function_call_arguments.delta",
            "item_id": id, "output_index": output_index, "delta": piece
        }));
    }
    let whole: String = pieces.concat();
    body += &event(json!({
        "type": "response.function_call_arguments.done",
        "item_id": id, "output_index": output_index, "arguments": whole
    }));
    body + &event(json!({
        "type": "response.output_item.done",
        "output_index": output_index,
        "item": function_call_json(&id, call_id, name, &whole)
    }))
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

/// O corpo de uma resposta de erro da API.
pub fn api_error(status: u16, kind: Option<&str>, code: Option<&str>, message: &str) -> Reply {
    Reply::json(
        status,
        json!({ "error": { "message": message, "type": kind, "param": null, "code": code } }),
    )
}

/// Um item `custom_tool_call` como sai no fim: o input é o texto livre da chamada.
pub fn custom_tool_call_json(id: &str, call_id: &str, name: &str, input: &str) -> Value {
    json!({
        "id": id, "type": "custom_tool_call", "status": "completed", "call_id": call_id,
        "name": name, "input": input
    })
}

/// O item `custom_tool_call` inteiro no stream: aberto, o input aos pedaços e fechado.
pub fn custom_tool_call_item(
    output_index: usize,
    call_id: &str,
    name: &str,
    pieces: &[&str],
) -> String {
    let id = format!("ctc_{call_id}");
    let mut body = event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": {
            "id": id, "type": "custom_tool_call", "status": "in_progress", "call_id": call_id,
            "name": name, "input": ""
        }
    }));
    for piece in pieces {
        body += &event(json!({
            "type": "response.custom_tool_call_input.delta",
            "item_id": id, "output_index": output_index, "delta": piece
        }));
    }
    let whole: String = pieces.concat();
    body += &event(json!({
        "type": "response.custom_tool_call_input.done",
        "item_id": id, "output_index": output_index, "input": whole
    }));
    body + &event(json!({
        "type": "response.output_item.done",
        "output_index": output_index,
        "item": custom_tool_call_json(&id, call_id, name, &whole)
    }))
}

/// Um item `compaction` como sai no fim: o resumo cifrado da compactação do servidor.
pub fn compaction_json(id: &str, encrypted: &str) -> Value {
    json!({ "id": id, "type": "compaction", "encrypted_content": encrypted })
}

/// O item `compaction` inteiro no stream, aberto e fechado com o resumo cifrado.
pub fn compaction_item(output_index: usize, id: &str, encrypted: &str) -> String {
    event(json!({
        "type": "response.output_item.added",
        "output_index": output_index,
        "item": { "id": id, "type": "compaction" }
    })) + &event(json!({
        "type": "response.output_item.done",
        "output_index": output_index,
        "item": compaction_json(id, encrypted)
    }))
}
