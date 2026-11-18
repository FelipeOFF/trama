//! O GitHub e o Copilot simulados no servidor local de teste: o device flow, a renovação, o
//! GraphQL do endpoint e a API do Copilot.

use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use trama_core::Timestamp;
use trama_llm::RetryPolicy;
use trama_llm::copilot::{Copilot, GitHub, Login};
use trama_llm::credentials::{Credential, Credentials, OAuthTokens, ProviderId};

use super::{MemoryKey, Recorded, Reply, TestServer};

/// O GitHub no servidor de teste: o site e a API no mesmo endereço.
pub fn github(server: &TestServer) -> GitHub {
    GitHub::at(server.base_url(), server.base_url())
}

/// Credenciais numa pasta temporária, sem variáveis de ambiente.
pub fn credentials() -> (tempfile::TempDir, Arc<Credentials>) {
    let dir = tempfile::tempdir().unwrap();
    let credentials = Credentials::new(dir.path(), MemoryKey::empty());
    (dir, Arc::new(credentials))
}

/// O login no GitHub do servidor de teste.
pub fn login(server: &TestServer, credentials: &Arc<Credentials>) -> Login {
    Login::new(credentials.clone()).with_github(github(server))
}

/// O provider com o GitHub do servidor de teste, sem retry.
pub fn provider(server: &TestServer, credentials: &Arc<Credentials>) -> Copilot {
    Copilot::new(login(server, credentials)).with_retry(RetryPolicy::never())
}

/// Guarda um login com o access token válido por `valid_for` e a API do Copilot em `api_url`.
pub fn signed_in(
    server: &TestServer,
    credentials: &Credentials,
    access: &str,
    valid_for: Duration,
) {
    let tokens = OAuthTokens::new("ghr_renovacao")
        .with_access(access, Some(from_now(valid_for)))
        .with_issuer(server.base_url())
        .with_api(server.base_url());
    credentials
        .set(&ProviderId::Copilot, Credential::OAuth(tokens))
        .unwrap();
}

/// Um modelo da listagem do Copilot, com os endpoints que ele aceita.
pub fn listed(id: &str, endpoints: &[&str]) -> Value {
    json!({
        "id": id,
        "name": format!("Modelo {id}"),
        "object": "model",
        "vendor": "OpenAI",
        "version": id,
        "preview": false,
        "model_picker_enabled": true,
        "policy": { "state": "enabled", "terms": "" },
        "capabilities": {
            "family": id,
            "object": "model_capabilities",
            "type": "chat",
            "tokenizer": "o200k_base",
            "limits": {
                "max_context_window_tokens": 200_000,
                "max_output_tokens": 64_000,
                "max_prompt_tokens": 136_000,
            },
            "supports": { "streaming": true, "tool_calls": true, "parallel_tool_calls": true },
        },
        "supported_endpoints": endpoints,
    })
}

/// A listagem de modelos do Copilot.
pub fn models(models: Vec<Value>) -> Reply {
    Reply::json(200, json!({ "object": "list", "data": models }))
}

/// A resposta do pedido de código de dispositivo, com o intervalo do polling em segundos e a
/// página de verificação do GitHub do servidor de teste.
pub fn device_code(server: &TestServer, interval: u64) -> Reply {
    device_code_with(
        &format!("{}/login/device", server.base_url()),
        interval,
        900,
    )
}

/// A resposta do pedido de código de dispositivo, com a página de verificação e o prazo.
pub fn device_code_with(verification_uri: &str, interval: u64, expires_in: u64) -> Reply {
    Reply::json(
        200,
        json!({
            "device_code": "codigo-do-dispositivo",
            "user_code": "WDJB-MJHT",
            "verification_uri": verification_uri,
            "expires_in": expires_in,
            "interval": interval,
        }),
    )
}

/// Um erro do polling, que o GitHub manda com status 200.
pub fn poll_error(error: &str) -> Reply {
    Reply::json(
        200,
        json!({
            "error": error,
            "error_description": format!("descrição de {error}"),
            "error_uri": "https://docs.github.com/developers/apps/authorizing-oauth-apps",
        }),
    )
}

/// Os tokens que o GitHub entrega no fim do device flow e na renovação.
pub fn tokens(access: &str, refresh: &str, expires_in: u64) -> Reply {
    Reply::json(
        200,
        json!({
            "access_token": access,
            "token_type": "bearer",
            "scope": "",
            "expires_in": expires_in,
            "refresh_token": refresh,
            "refresh_token_expires_in": 15_811_200,
        }),
    )
}

/// A resposta do GraphQL com o endpoint da API do Copilot.
pub fn endpoint(api: &str) -> Reply {
    Reply::json(
        200,
        json!({ "data": { "viewer": { "copilotEndpoints": { "api": api } } } }),
    )
}

/// Os campos de um corpo `application/x-www-form-urlencoded`, na ordem.
pub fn form(request: &Recorded) -> Vec<(String, String)> {
    let body = String::from_utf8(request.body.clone()).unwrap();
    body.split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (decode(name), decode(value))
        })
        .collect()
}

fn decode(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut decoded = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).unwrap();
            decoded.push(u8::from_str_radix(hex, 16).unwrap());
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).unwrap()
}

/// O campo `name` de um corpo de formulário.
pub fn field(request: &Recorded, name: &str) -> Option<String> {
    form(request)
        .into_iter()
        .find(|(key, _)| key == name)
        .map(|(_, value)| value)
}

/// O instante de agora, mais `offset`.
pub fn from_now(offset: Duration) -> Timestamp {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    Timestamp::from_millis(i64::try_from((now + offset).as_millis()).unwrap())
}

/// Os tokens guardados de um login do Copilot.
pub fn stored(credentials: &Credentials) -> OAuthTokens {
    match credentials.get(&ProviderId::Copilot).unwrap() {
        Some(Credential::OAuth(tokens)) => tokens,
        other => panic!("o login do Copilot não foi guardado: {other:?}"),
    }
}

/// O corpo de um request como JSON, ou `Value::Null` sem corpo.
pub fn body(request: &Recorded) -> Value {
    if request.body.is_empty() {
        Value::Null
    } else {
        request.json()
    }
}
