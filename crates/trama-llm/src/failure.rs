//! A classificação das falhas comum a todos os providers (F08).

use std::time::Duration;

use reqwest::header::{HeaderMap, RETRY_AFTER};
use serde_json::Value;
use trama_core::FailureCategory;

/// O `retry-after` da resposta, só como inteiro de segundos (F03). Data HTTP, fração e
/// `retry-after-ms` não são lidos.
pub fn retry_after(headers: &HeaderMap) -> Option<Duration> {
    let value = headers.get(RETRY_AFTER)?.to_str().ok()?;
    value.parse().ok().map(Duration::from_secs)
}

/// A categoria de uma resposta de erro pelo status HTTP e pelo corpo, quando o corpo não tem a
/// forma de erro do provider.
pub fn from_http_status(status: u16, body: &str) -> FailureCategory {
    match status {
        400 if is_invalid_encrypted_content(body) => FailureCategory::InvalidEncryptedContent,
        400 => invalid_request(body),
        401 => FailureCategory::Authentication,
        402 => FailureCategory::BillingOrQuota,
        403 => FailureCategory::PermissionDenied,
        404 => FailureCategory::NotFound,
        408 | 504 => FailureCategory::Timeout,
        409 => FailureCategory::Conflict,
        413 => FailureCategory::PromptTooLong {
            tokens: prompt_too_long(body),
        },
        429 => FailureCategory::RateLimited,
        503 | 529 => FailureCategory::Overloaded,
        500..=599 => FailureCategory::ServerError,
        _ => FailureCategory::Unknown,
    }
}

/// Os tokens do prompt numa mensagem `prompt is too long: N tokens…`; só com esse prefixo exato.
pub fn prompt_too_long(message: &str) -> Option<u64> {
    let rest = message.strip_prefix("prompt is too long: ")?;
    let (tokens, _) = rest.split_once(" tokens")?;
    tokens.parse().ok()
}

/// Se a mensagem diz que o pedido passou da janela de contexto, sem dizer quanto.
fn exceeds_context_window(message: &str) -> bool {
    message.contains("context_length_exceeded") || message.contains("exceeds the context window")
}

/// Se o corpo é um JSON com `code` (em `error` ou na raiz) `invalid_encrypted_content`.
fn is_invalid_encrypted_content(body: &str) -> bool {
    let Ok(body) = serde_json::from_str::<Value>(body) else {
        return false;
    };
    let code = body
        .get("error")
        .and_then(|error| error.get("code"))
        .or_else(|| body.get("code"));
    code.and_then(Value::as_str) == Some("invalid_encrypted_content")
}

fn invalid_request(body: &str) -> FailureCategory {
    match prompt_too_long(body) {
        Some(tokens) => FailureCategory::PromptTooLong {
            tokens: Some(tokens),
        },
        None if exceeds_context_window(body) => FailureCategory::PromptTooLong { tokens: None },
        None => FailureCategory::InvalidRequest,
    }
}
