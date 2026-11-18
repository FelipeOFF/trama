//! O provider Anthropic pela Messages API em SSE.

mod events;

use std::fmt;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role};

use crate::credentials::{self, Credentials, ProviderId};
use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Provider, Request};

/// O endereço base da API da Anthropic.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// A versão da API que vai em `anthropic-version` (F13).
const API_VERSION: &str = "2023-06-01";

/// A Anthropic, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct Anthropic {
    auth: Auth,
    base_url: String,
    client: reqwest::Client,
}

/// De onde vem a chave de cada request.
#[derive(Clone)]
enum Auth {
    /// A chave que quem chamou passou.
    Key(String),
    /// A chave resolvida a cada request: a variável de ambiente, senão a guardada.
    Credentials(Arc<Credentials>),
}

impl Anthropic {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Anthropic::with_auth(Auth::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `ANTHROPIC_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Anthropic::with_auth(Auth::Credentials(credentials))
    }

    fn with_auth(auth: Auth) -> Self {
        Anthropic {
            auth,
            base_url: DEFAULT_BASE_URL.to_owned(),
            client: reqwest::Client::new(),
        }
    }

    /// Troca o endereço base, para um proxy ou o servidor local dos testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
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
            .header("anthropic-version", API_VERSION)
            .header("content-type", "application/json")
            .body(body(&request).to_string());
        let auth = self.auth.clone();
        stream::spawn(cancel, async move {
            let api_key = match auth {
                Auth::Key(key) => key,
                Auth::Credentials(credentials) => {
                    credentials::api_key(credentials, ProviderId::Anthropic).await?
                }
            };
            let response = http
                .header("x-api-key", api_key.trim())
                .send()
                .await
                .map_err(|error| stream::network(&error))?;
            let status = response.status();
            if !status.is_success() {
                let message = response.text().await.unwrap_or_default();
                return Err(unclassified(Some(status.as_u16()), message));
            }
            Ok(SseAttempt::new(response, events::Messages::default()))
        })
    }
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

/// Uma falha do provider ainda sem classificação.
// TODO(#35): classificar pelo status, pelo `error.type` e pela mensagem.
fn unclassified(status: Option<u16>, message: String) -> Failure {
    Failure {
        category: FailureCategory::Unknown,
        status,
        message,
    }
}
