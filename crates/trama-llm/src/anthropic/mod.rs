//! O provider Anthropic pela Messages API em SSE.

mod events;
mod models;

use std::fmt;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role};

use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Model, ModelsFuture, Provider, Request, Thinking};

/// O endereço base da API da Anthropic.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// A versão da API que vai em `anthropic-version` (F13).
const API_VERSION: &str = "2023-06-01";

/// A Anthropic, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct Anthropic {
    api_key: String,
    base_url: String,
    client: reqwest::Client,
}

impl Anthropic {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Anthropic {
            api_key: api_key.into(),
            base_url: DEFAULT_BASE_URL.to_owned(),
            client: reqwest::Client::new(),
        }
    }

    /// Troca o endereço base, para um proxy ou o servidor local dos testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// O endereço de um caminho da API, como `/v1/models`.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    /// Um request à API com a chave e a versão.
    fn request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
    ) -> reqwest::RequestBuilder {
        self.client
            .request(method, url)
            .header("x-api-key", self.api_key.trim())
            .header("anthropic-version", API_VERSION)
    }

    /// Lê a resposta JSON de um request: status fora de 2xx e corpo ilegível viram falha.
    async fn json<T: DeserializeOwned>(http: reqwest::RequestBuilder) -> Result<T, Failure> {
        let response = http.send().await.map_err(|error| stream::network(&error))?;
        let status = response.status();
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        if !status.is_success() {
            return Err(unclassified(Some(status.as_u16()), body));
        }
        serde_json::from_str(&body).map_err(|error| Failure {
            category: FailureCategory::Internal,
            status: Some(status.as_u16()),
            message: format!("resposta ilegível da Anthropic: {error}"),
        })
    }

    /// Todos os modelos da listagem, página por página.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let mut models = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut url =
                reqwest::Url::parse(&self.url("/v1/models")).map_err(|error| Failure {
                    category: FailureCategory::Internal,
                    status: None,
                    message: format!("endereço inválido da Anthropic: {error}"),
                })?;
            url.query_pairs_mut().append_pair("limit", "1000");
            if let Some(after) = &after {
                url.query_pairs_mut().append_pair("after_id", after);
            }
            let page: models::Page = Self::json(self.request(reqwest::Method::GET, url)).await?;
            models.extend(page.data.into_iter().map(models::Listed::into_model));
            match page.last_id {
                Some(last) if page.has_more => after = Some(last),
                _ => return Ok(models),
            }
        }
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
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let mut http = self
            .request(reqwest::Method::POST, self.url("/v1/messages"))
            .header("content-type", "application/json");
        let betas = models::betas(&request.model);
        if !betas.is_empty() {
            http = http.header("anthropic-beta", betas.join(","));
        }
        let http = http.body(body(&request).to_string());
        stream::spawn(cancel, async move {
            let response = http.send().await.map_err(|error| stream::network(&error))?;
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
    match request.thinking {
        Thinking::Off => {}
        Thinking::Budget { tokens } => {
            body["thinking"] = json!({ "type": "enabled", "budget_tokens": tokens });
        }
        Thinking::Adaptive { effort } => {
            body["thinking"] = json!({ "type": "adaptive" });
            if let Some(effort) = effort {
                body["output_config"] = json!({ "effort": effort.as_str() });
            }
        }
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
