//! O provider Anthropic pela Messages API em SSE.

mod events;
mod models;
mod workspace;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{ContentBlock, FailureCategory, Reasoning, Role, ThreadId};

use crate::auth::Auth;
use crate::credentials::{Credentials, ProviderId};
use crate::headers::{Headers, InvalidHeader};
use crate::stream::{self, SseAttempt};
use crate::{
    EventStream, Failure, Model, ModelsFuture, Provider, Request, RetryPolicy, Thinking, failure,
};

pub use workspace::{Workspace, needs_workspace};

/// O endereço base da API da Anthropic.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// A versão da API que vai em `anthropic-version` (F13).
const API_VERSION: &str = "2023-06-01";

/// O status da API sobrecarregada, que vira `Overloaded` sem ler o corpo, como na referência.
const OVERLOADED: u16 = 529;

/// Quanto a contagem remota de tokens espera antes de desistir (F12).
const COUNT_TIMEOUT: Duration = Duration::from_secs(20);

/// A Anthropic, com uma chave de API, um endereço base e, para a chave que exige, um workspace.
#[derive(Clone)]
pub struct Anthropic {
    auth: Auth,
    /// Os betas de todo request de modelo, no lugar dos betas de cada modelo da Anthropic.
    betas: Option<&'static [&'static str]>,
    base_url: String,
    workspace: Option<String>,
    /// Os headers extras de um provider custom na Messages.
    headers: Headers,
    /// Em que header a chave vai.
    key_header: KeyHeader,
    client: reqwest::Client,
    retry: RetryPolicy,
}

/// Em que header a chave vai.
#[derive(Debug, Clone, Copy)]
enum KeyHeader {
    /// Em `x-api-key`, como na Anthropic.
    ApiKey,
    /// Em `x-api-key` e em `Authorization: Bearer`.
    Both,
    /// Só em `Authorization: Bearer`.
    Bearer,
}

impl Anthropic {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Anthropic::with_auth(Auth::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `ANTHROPIC_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Anthropic::with_auth(Auth::Credentials(credentials, ProviderId::Anthropic))
    }

    pub(crate) fn with_auth(auth: Auth) -> Self {
        Anthropic {
            auth,
            betas: None,
            base_url: DEFAULT_BASE_URL.to_owned(),
            workspace: None,
            headers: Headers::default(),
            key_header: KeyHeader::ApiKey,
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            retry: RetryPolicy::default(),
        }
    }

    pub(crate) fn set_auth(&mut self, auth: Auth) {
        self.auth = auth;
    }

    pub(crate) fn add_header(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        self.headers.push(name, value)
    }

    /// Manda a chave também em `Authorization: Bearer`, além de `x-api-key`, como pede o
    /// OpenCode.
    pub(crate) fn with_bearer(mut self) -> Self {
        self.key_header = KeyHeader::Both;
        self
    }

    /// Manda a chave só em `Authorization: Bearer`, sem `x-api-key`, como os serviços que falam
    /// a Messages com um token, como o Copilot.
    pub(crate) fn with_only_bearer(mut self) -> Self {
        self.key_header = KeyHeader::Bearer;
        self
    }

    /// Manda estes betas em todo request de modelo, no lugar dos da tabela da Anthropic.
    pub(crate) fn set_betas(&mut self, betas: &'static [&'static str]) {
        self.betas = Some(betas);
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

    /// Escolhe o workspace da organização na Anthropic, que vai em `anthropic-workspace-id` nos
    /// requests de modelo. A lista sai de [`Anthropic::workspaces`].
    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    /// Os workspaces que a chave alcança, para a chave que exige um (ver [`needs_workspace`]).
    pub async fn workspaces(&self) -> Result<Vec<Workspace>, Failure> {
        let api_key = self.auth.key().await?;
        self.list("/v1/organizations/workspaces", 100, |url| {
            self.request(reqwest::Method::GET, url, None, api_key.as_deref())
        })
        .await
    }

    /// Conta os tokens de entrada do request no `count_tokens` da API, com os mesmos headers do
    /// stream. Desiste em 20 s, com falha `Timeout`.
    pub async fn count_tokens(&self, request: &Request) -> Result<u64, Failure> {
        let mut body = body(request);
        if let Some(fields) = body.as_object_mut() {
            // O count_tokens só lê a entrada: o que controla a saída não vai.
            for field in ["stream", "max_tokens", "output_config"] {
                fields.remove(field);
            }
        }
        let api_key = self.auth.key().await?;
        let http = self
            .model_request(
                "/v1/messages/count_tokens",
                &request.model,
                request.session,
                api_key.as_deref(),
            )
            .body(body.to_string());
        let count = tokio::time::timeout(COUNT_TIMEOUT, Self::json::<Count>(http))
            .await
            .map_err(|_| {
                Failure::new(
                    FailureCategory::Timeout,
                    None,
                    format!(
                        "a contagem de tokens da Anthropic passou de {} s",
                        COUNT_TIMEOUT.as_secs()
                    ),
                )
            })??;
        Ok(count.input_tokens)
    }

    /// O endereço de um caminho da API, como `/v1/models`.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    /// Um request à API com a versão, os headers extras da thread `session` e a chave, quando há
    /// uma.
    fn request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
        session: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let http = self
            .headers
            .apply(self.client.request(method, url), session)
            .header("anthropic-version", API_VERSION);
        let Some(api_key) = api_key.map(str::trim) else {
            return http;
        };
        match self.key_header {
            KeyHeader::ApiKey => http.header("x-api-key", api_key),
            KeyHeader::Both => http.header("x-api-key", api_key).bearer_auth(api_key),
            KeyHeader::Bearer => http.bearer_auth(api_key),
        }
    }

    /// Um request de modelo: como [`Anthropic::request`], com o workspace escolhido.
    fn scoped(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
        session: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let http = self.request(method, url, session, api_key);
        match &self.workspace {
            Some(workspace) => http.header("anthropic-workspace-id", workspace),
            None => http,
        }
    }

    /// Um POST de modelo com corpo JSON e os betas do modelo em `anthropic-beta`.
    fn model_request(
        &self,
        path: &str,
        model: &str,
        session: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let http = self
            .scoped(reqwest::Method::POST, self.url(path), session, api_key)
            .header("content-type", "application/json");
        let betas = self.betas.unwrap_or_else(|| models::betas(model));
        if betas.is_empty() {
            http
        } else {
            http.header("anthropic-beta", betas.join(","))
        }
    }

    /// Lê a resposta JSON de um request: status fora de 2xx vira a falha classificada, e corpo
    /// ilegível, falha `Internal`.
    async fn json<T: DeserializeOwned>(http: reqwest::RequestBuilder) -> Result<T, Failure> {
        let response = http.send().await.map_err(|error| stream::network(&error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(error_response(response).await);
        }
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        serde_json::from_str(&body).map_err(|error| {
            Failure::new(
                FailureCategory::Internal,
                Some(status.as_u16()),
                format!("resposta ilegível da Anthropic: {error}"),
            )
        })
    }

    /// Todos os itens de uma listagem da API, página por página, com `limit` itens por página.
    async fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        limit: u32,
        request: impl Fn(reqwest::Url) -> reqwest::RequestBuilder,
    ) -> Result<Vec<T>, Failure> {
        let mut items = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut url = reqwest::Url::parse(&self.url(path)).map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("endereço inválido da Anthropic: {error}"),
                )
            })?;
            url.query_pairs_mut()
                .append_pair("limit", &limit.to_string());
            if let Some(after) = &after {
                url.query_pairs_mut().append_pair("after_id", after);
            }
            let page: Page<T> = Self::json(request(url)).await?;
            items.extend(page.data);
            match page.last_id {
                Some(last) if page.has_more => after = Some(last),
                _ => return Ok(items),
            }
        }
    }

    /// Todos os modelos da listagem.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let api_key = self.auth.key().await?;
        let listed: Vec<models::Listed> = self
            .list("/v1/models", 1000, |url| {
                self.scoped(reqwest::Method::GET, url, None, api_key.as_deref())
            })
            .await?;
        Ok(listed.into_iter().map(models::Listed::into_model).collect())
    }
}

/// A resposta do `count_tokens`.
#[derive(Debug, Deserialize)]
struct Count {
    input_tokens: u64,
}

/// Uma página de uma listagem da API.
#[derive(Debug, Deserialize)]
struct Page<T> {
    data: Vec<T>,
    #[serde(default)]
    has_more: bool,
    #[serde(default)]
    last_id: Option<String>,
}

impl fmt::Debug for Anthropic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("Anthropic")
            .field("base_url", &self.base_url)
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl Provider for Anthropic {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        let body = body(&request).to_string();
        let model = request.model;
        let session = request.session;
        stream::spawn(cancel, self.retry, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let model = model.clone();
            let body = body.clone();
            async move {
                let api_key = provider.auth.key().await?;
                open(
                    provider
                        .model_request("/v1/messages", &model, session, api_key.as_deref())
                        .body(body),
                )
                .await
            }
        })
    }
}

/// Manda o request e abre a leitura da resposta, ou devolve a falha da resposta de erro.
async fn open(http: reqwest::RequestBuilder) -> Result<SseAttempt<events::Messages>, Failure> {
    let response = http.send().await.map_err(|error| stream::network(&error))?;
    if response.status().is_success() {
        Ok(SseAttempt::new(response, events::Messages::default()))
    } else {
        Err(error_response(response).await)
    }
}

/// A falha de uma resposta com status de erro (F08): o 529 sem ler o corpo, qualquer outro com
/// `retry-after` como limite de uso, e o resto pelo corpo. O corpo cortado é erro de rede.
async fn error_response(response: reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    let retry_after = failure::retry_after(response.headers());
    let mut failure = if status == OVERLOADED {
        Failure::new(
            FailureCategory::Overloaded,
            Some(status),
            "a API da Anthropic está sobrecarregada",
        )
    } else {
        let body = match response.text().await {
            Ok(body) => body,
            Err(error) => return stream::network(&error),
        };
        let mut failure = error_body(status, body);
        // Qualquer erro com `retry-after` é limite de uso, como na referência.
        if retry_after.is_some() {
            failure.category = FailureCategory::RateLimited;
        }
        failure
    };
    failure.retry_after = retry_after;
    failure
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
    // O thinking pede o resumo: nos Claude 5, sem `display`, o raciocínio chega vazio (F27).
    match request.thinking {
        Thinking::Unrequested | Thinking::Disabled => {}
        Thinking::Budget { tokens } => {
            body["thinking"] =
                json!({ "type": "enabled", "budget_tokens": tokens, "display": "summarized" });
        }
        Thinking::Adaptive { effort } => {
            body["thinking"] = json!({ "type": "adaptive", "display": "summarized" });
            if let Some(effort) = effort {
                body["output_config"] = json!({ "effort": effort.as_str() });
            }
        }
    }
    // A API recusa `tool_choice` sem tools. `eager_input_streaming` fica de fora (F14).
    if !request.tools.is_empty() {
        let tools: Vec<Value> = request
            .tools
            .iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "input_schema": tool.input_schema,
                })
            })
            .collect();
        body["tools"] = Value::Array(tools);
        body["tool_choice"] = json!({ "type": request.tool_choice.as_str() });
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

/// A falha pelo corpo de uma resposta de erro: pelo `error.type`, quando o corpo tem a forma de
/// erro da API, senão pelo status.
fn error_body(status: u16, body: String) -> Failure {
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
