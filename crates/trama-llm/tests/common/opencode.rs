//! O `OpenCode` Zen e o Go no servidor local de teste: a validação da chave, a listagem de modelos,
//! o catálogo de metadados e o request de cada API.

use serde_json::{Value, json};
use trama_core::Role;
use trama_llm::opencode::OpenCode;
use trama_llm::{CancellationToken, EventStream, Provider, Request, RetryPolicy};

use super::{Reply, TestServer, message};

pub const ZEN_KEY: &str = "sk-zen-teste";
pub const GO_KEY: &str = "sk-go-teste";

/// O caminho do endpoint de uso no servidor de teste, como o da referência.
pub const USAGE_PATH: &str = "/zen/go/v1/usage";
/// O caminho do catálogo de metadados no servidor de teste.
pub const CATALOG_PATH: &str = "/api.json";

/// Aponta o provider para o servidor de teste, sem retry.
pub fn on_server(provider: OpenCode, server: &TestServer) -> OpenCode {
    provider
        .with_base_url(server.base_url())
        .with_usage_url(format!("{}{USAGE_PATH}", server.base_url()))
        .with_catalog_url(format!("{}{CATALOG_PATH}", server.base_url()))
        .with_retry(RetryPolicy::never())
}

/// O `OpenCode` Zen com uma chave fixa, no servidor de teste.
pub fn zen(server: &TestServer) -> OpenCode {
    on_server(OpenCode::zen(ZEN_KEY), server)
}

/// O `OpenCode` Go com uma chave fixa, no servidor de teste.
pub fn go(server: &TestServer) -> OpenCode {
    on_server(OpenCode::go(GO_KEY), server)
}

/// Um request de uma mensagem da pessoa ao modelo, sem cancelamento.
pub fn ask(provider: &OpenCode, model: &str, text: &str) -> EventStream {
    let request = Request::new(model, vec![message(Role::User, text)], 1024);
    provider.stream(request, CancellationToken::new())
}

/// O endpoint de uso aceitando a chave.
pub fn usage_ok() -> Reply {
    Reply::json(200, json!({ "usage": [] }))
}

/// A listagem `/v1/models` com estes ids, no formato da `OpenAI`.
pub fn listing(ids: &[&str]) -> Reply {
    let data: Vec<Value> = ids
        .iter()
        .map(|id| json!({ "id": id, "object": "model", "owned_by": "opencode" }))
        .collect();
    Reply::json(200, json!({ "object": "list", "data": data }))
}

/// O catálogo de metadados com um provider (`opencode` ou `opencode-go`), o pacote padrão dele
/// e os modelos.
pub fn catalog(provider: &str, npm: &str, models: Value) -> Reply {
    Reply::json(
        200,
        json!({ provider: { "id": provider, "npm": npm, "models": models } }),
    )
}

/// Um modelo do catálogo que chama tools, lê e escreve texto, com limites e preço.
pub fn catalog_model(id: &str, name: &str) -> Value {
    json!({
        "id": id,
        "name": name,
        "reasoning": false,
        "tool_call": true,
        "modalities": { "input": ["text"], "output": ["text"] },
        "limit": { "context": 200_000, "output": 32_000 },
        "cost": { "input": 1.5, "output": 6.0 },
    })
}
