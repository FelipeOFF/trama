//! O provider Anthropic pela Messages API em SSE.

mod events;

use std::fmt;
use std::time::Duration;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role};

use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Provider, Request, RetryPolicy, failure};

/// O endereço base da API da Anthropic.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// A versão da API que vai em `anthropic-version` (F13).
const API_VERSION: &str = "2023-06-01";

/// O status da API sobrecarregada, que vira `Overloaded` sem ler o corpo, como na referência.
const OVERLOADED: u16 = 529;

/// A Anthropic, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct Anthropic {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
    retry: RetryPolicy,
}

impl Anthropic {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Anthropic {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            retry: RetryPolicy::default(),
        }
    }

    /// Troca o endereço base, para um proxy ou o servidor local dos testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.client = crate::http::client(connect_timeout);
        self
    }

    /// Troca a política de retry.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }
}

impl fmt::Debug for Anthropic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("Anthropic")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Provider for Anthropic {
    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let url = format!("{}/v1/messages", self.base_url.trim_end_matches('/'));
        let http = self
            .client
            .post(url)
            .header("x-api-key", self.api_key.trim())
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .body(body(&request).to_string());
        stream::spawn(cancel, self.retry, move || {
            // O corpo é texto em memória: a cópia não falha.
            let http = http.try_clone().expect("o corpo do request é clonável");
            open(http)
        })
    }
}

/// Manda o request e abre a leitura da resposta, ou devolve a falha da resposta de erro.
async fn open(http: reqwest::RequestBuilder) -> Result<SseAttempt<events::Messages>, Failure> {
    let response = http.send().await.map_err(|error| stream::network(&error))?;
    if response.status().is_success() {
        return Ok(SseAttempt::new(response, events::Messages::default()));
    }
    let status = response.status().as_u16();
    let retry_after = failure::retry_after(response.headers());
    let mut failure = if status == OVERLOADED {
        Failure::new(
            FailureCategory::Overloaded,
            Some(status),
            "a API da Anthropic está sobrecarregada",
        )
    } else {
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        let mut failure = error_response(status, body);
        // Qualquer erro com `retry-after` é limite de uso, como na referência.
        if retry_after.is_some() {
            failure.category = FailureCategory::RateLimited;
        }
        failure
    };
    failure.retry_after = retry_after;
    Err(failure)
}

/// O corpo do request na Messages API.
///
/// As mensagens de sistema do transcript entram no `system`, depois do system prompt e na ordem
/// em que aparecem.
fn body(request: &Request) -> Value {
    let mut system: Vec<&str> = request.system.iter().map(String::as_str).collect();
    let mut messages = Vec::new();
    for message in &request.messages {
        let role = match message.role {
            Role::User => "user",
            Role::Assistant => "assistant",
            Role::System => {
                system.extend(message.content.iter().filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                }));
                continue;
            }
        };
        let content: Vec<Value> = message.content.iter().filter_map(block).collect();
        messages.push(json!({ "role": role, "content": content }));
    }
    let mut body = json!({
        "model": request.model,
        "max_tokens": request.max_output_tokens,
        "stream": true,
        "messages": messages,
    });
    if !system.is_empty() {
        body["system"] = Value::String(system.join("\n\n"));
    }
    body
}

/// Um bloco de conteúdo do transcript no formato da Messages API.
///
/// Raciocínio sem o dado da Anthropic (sem assinatura, ou de outra API) não volta: a API recusa
/// thinking sem assinatura.
fn block(block: &ContentBlock) -> Option<Value> {
    let value = match block {
        ContentBlock::Text { text } => json!({ "type": "text", "text": text }),
        ContentBlock::Thinking(Reasoning::Anthropic {
            thinking,
            signature,
        }) => json!({ "type": "thinking", "thinking": thinking, "signature": signature }),
        ContentBlock::Thinking(Reasoning::AnthropicRedacted { data }) => {
            json!({ "type": "redacted_thinking", "data": data })
        }
        ContentBlock::Thinking(
            Reasoning::Plain { .. } | Reasoning::Responses { .. } | Reasoning::Gemini { .. },
        ) => return None,
        ContentBlock::ToolUse { id, name, input } => {
            json!({ "type": "tool_use", "id": id, "name": name, "input": input })
        }
        ContentBlock::ToolResult {
            tool_use_id,
            content,
            is_error,
        } => json!({
            "type": "tool_result", "tool_use_id": tool_use_id, "content": content, "is_error": is_error
        }),
    };
    Some(value)
}

/// A falha de uma resposta com status de erro: pelo `error.type` do corpo, quando ele tem a forma
/// de erro da API, senão pelo status.
fn error_response(status: u16, body: String) -> Failure {
    match events::api_error(&body) {
        Some(error) => api_failure(Some(status), error),
        None => Failure::new(failure::from_http_status(status, &body), Some(status), body),
    }
}

/// A falha de um erro da API, do corpo de uma resposta ou do evento `error` no meio do stream.
fn api_failure(status: Option<u16>, error: events::ApiError) -> Failure {
    Failure::new(category(&error), status, error.message)
}

/// O começo da mensagem de saldo esgotado, que a API manda como `invalid_request_error`.
const LOW_CREDIT: &str = "Your credit balance is too low to access the Anthropic API.";

/// A categoria de um erro da API pelo `error.type` e, no pedido inválido, pela mensagem.
fn category(error: &events::ApiError) -> FailureCategory {
    match error.kind.as_str() {
        "invalid_request_error" => match failure::prompt_too_long(&error.message) {
            Some(tokens) => FailureCategory::PromptTooLong {
                tokens: Some(tokens),
            },
            None if error.message.starts_with(LOW_CREDIT) => FailureCategory::BillingOrQuota,
            None => FailureCategory::InvalidRequest,
        },
        "authentication_error" => FailureCategory::Authentication,
        "billing_error" => FailureCategory::BillingOrQuota,
        "permission_error" => FailureCategory::PermissionDenied,
        "not_found_error" => FailureCategory::NotFound,
        "conflict_error" => FailureCategory::Conflict,
        "request_too_large" => FailureCategory::PromptTooLong {
            tokens: failure::prompt_too_long(&error.message),
        },
        "rate_limit_error" => FailureCategory::RateLimited,
        "timeout_error" => FailureCategory::Timeout,
        "api_error" => FailureCategory::ServerError,
        "overloaded_error" => FailureCategory::Overloaded,
        _ => FailureCategory::Unknown,
    }
}
