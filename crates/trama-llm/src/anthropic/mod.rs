//! O provider Anthropic pela Messages API em SSE.

mod events;
pub(crate) mod models;
mod workspace;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use crate::api_request::{ApiBlock as ContentBlock, ApiRequest};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, NativeCompaction, Reasoning, Role, ThreadId};

use crate::credentials::{Credentials, ProviderId};
use crate::headers::InvalidHeader;
use crate::http::{self, Service};
use crate::request_credential::RequestCredential;
use crate::stream::{self, SseAttempt};
use crate::{
    CacheMode, EventStream, Failure, Model, ModelsFuture, PromptCache, Provider, Request,
    RetryPolicy, Thinking, failure,
};

pub use workspace::{Workspace, needs_workspace};

/// O endereço base da API da Anthropic.
pub const DEFAULT_BASE_URL: &str = "https://api.anthropic.com";

/// A versão da API que vai em `anthropic-version` (F13).
const API_VERSION: &str = "2023-06-01";

/// O status da API sobrecarregada, que vira `Overloaded` sem ler o corpo, como na referência.
const OVERLOADED: u16 = 529;

/// O menor gatilho que a compactação nativa aceita, em tokens de entrada.
const MIN_COMPACTION_TRIGGER: u64 = 50_000;

/// Quanto a contagem remota de tokens espera antes de desistir (F12).
const COUNT_TIMEOUT: Duration = Duration::from_secs(20);

/// A Anthropic, com uma chave de API, um endereço base e, para a chave que exige, um workspace.
#[derive(Clone)]
pub struct Anthropic {
    service: Service,
    /// Os betas de todo request de modelo, no lugar dos betas de cada modelo da Anthropic.
    betas: Option<&'static [&'static str]>,
    workspace: Option<String>,
    /// Em que header a chave vai.
    key_header: KeyHeader,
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
        Self::with_credential(RequestCredential::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `ANTHROPIC_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Self::with_credential(RequestCredential::Credentials(
            credentials,
            ProviderId::Anthropic,
        ))
    }

    pub(crate) fn with_credential(credential: RequestCredential) -> Self {
        Self {
            service: Service::new(DEFAULT_BASE_URL, credential),
            betas: None,
            workspace: None,
            key_header: KeyHeader::ApiKey,
        }
    }

    pub(crate) fn set_credential(&mut self, credential: RequestCredential) {
        self.service.credential = credential;
    }

    pub(crate) fn add_static_header(&mut self, name: &'static str, value: &'static str) {
        self.service.headers.push_static(name, value);
    }

    pub(crate) fn add_header(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        self.service.add_header(name, value)
    }

    /// Manda a chave também em `Authorization: Bearer`, além de `x-api-key`, como pede o
    /// `OpenCode`.
    pub(crate) const fn with_bearer(mut self) -> Self {
        self.key_header = KeyHeader::Both;
        self
    }

    /// Manda a chave só em `Authorization: Bearer`, sem `x-api-key`, como os serviços que falam
    /// a Messages com um token, como o Copilot.
    pub(crate) const fn with_only_bearer(mut self) -> Self {
        self.key_header = KeyHeader::Bearer;
        self
    }

    /// Manda estes betas em todo request de modelo, no lugar dos da tabela da Anthropic.
    pub(crate) const fn set_betas(&mut self, betas: &'static [&'static str]) {
        self.betas = Some(betas);
    }

    /// Troca o endereço base, para um proxy ou o servidor local dos testes.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.service.base_url = base_url.into();
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.service.set_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub const fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.service.retry = retry;
        self
    }

    /// Escolhe o workspace da organização na Anthropic, que vai em `anthropic-workspace-id` nos
    /// requests de modelo. A lista sai de [`Anthropic::workspaces`].
    #[must_use]
    pub fn with_workspace(mut self, workspace: impl Into<String>) -> Self {
        self.workspace = Some(workspace.into());
        self
    }

    /// Os workspaces que a chave alcança, para a chave que exige um (ver [`needs_workspace`]).
    pub async fn workspaces(&self) -> Result<Vec<Workspace>, Failure> {
        self.list("/v1/organizations/workspaces", 100, |url, api_key| {
            self.request(reqwest::Method::GET, url, None, api_key)
        })
        .await
    }

    /// Conta os tokens de entrada do request no `count_tokens` da API, com os mesmos headers do
    /// stream. Desiste em 20 s, com falha `Timeout`.
    pub async fn count_tokens(&self, request: &Request) -> Result<u64, Failure> {
        let mut body = body(&ApiRequest::from(request.clone()));
        if let Some(fields) = body.as_object_mut() {
            // O count_tokens só lê a entrada: o que controla a saída não vai.
            for field in ["stream", "max_tokens", "output_config"] {
                fields.remove(field);
            }
        }
        let api_key = self.service.credential.key(&self.service.base_url).await?;
        let http = self
            .model_request(
                "/v1/messages/count_tokens",
                &request.model,
                request.thread,
                api_key.as_deref(),
            )?
            .body(body.to_string());
        let count = tokio::time::timeout(COUNT_TIMEOUT, json::<Count>(http))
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

    /// Um request à API com a versão, os headers extras da thread `thread` e a chave, quando há
    /// uma.
    fn request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
        thread: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        let http = self
            .service
            .request(method, url, thread)?
            .header("anthropic-version", API_VERSION);
        let Some(api_key) = api_key.map(str::trim) else {
            return Ok(http);
        };
        Ok(match self.key_header {
            KeyHeader::ApiKey => http.header("x-api-key", api_key),
            KeyHeader::Both => http.header("x-api-key", api_key).bearer_auth(api_key),
            KeyHeader::Bearer => http.bearer_auth(api_key),
        })
    }

    /// Um request de modelo: como [`Anthropic::request`], com o workspace escolhido.
    fn scoped(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
        thread: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        let http = self.request(method, url, thread, api_key)?;
        Ok(match &self.workspace {
            Some(workspace) => http.header("anthropic-workspace-id", workspace),
            None => http,
        })
    }

    /// Um POST de modelo com corpo JSON e os betas do modelo em `anthropic-beta`.
    fn model_request(
        &self,
        path: &str,
        model: &str,
        thread: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        let http = self
            .scoped(
                reqwest::Method::POST,
                self.service.url(path),
                thread,
                api_key,
            )?
            .header("content-type", "application/json");
        let betas = self.betas.unwrap_or_else(|| models::betas(model));
        Ok(if betas.is_empty() {
            http
        } else {
            http.header("anthropic-beta", betas.join(","))
        })
    }

    /// Todos os itens de uma listagem da API, página por página, com `limit` itens por página.
    async fn list<T: DeserializeOwned>(
        &self,
        path: &str,
        limit: u32,
        request: impl Fn(reqwest::Url, Option<&str>) -> Result<reqwest::RequestBuilder, Failure>,
    ) -> Result<Vec<T>, Failure> {
        let mut items = Vec::new();
        let mut after: Option<String> = None;
        loop {
            let mut url = reqwest::Url::parse(&self.service.url(path)).map_err(|error| {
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
            let api_key = self.service.credential.key(&self.service.base_url).await?;
            let page: Page<T> = json(request(url, api_key.as_deref())?).await?;
            items.extend(page.data);
            match page.last_id {
                Some(last) if page.has_more => after = Some(last),
                _ => return Ok(items),
            }
        }
    }

    /// Todos os modelos da listagem.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let listed: Vec<models::Listed> = self
            .list("/v1/models", 1000, |url, api_key| {
                self.scoped(reqwest::Method::GET, url, None, api_key)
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
            .field("base_url", &self.service.base_url)
            .field("workspace", &self.workspace)
            .finish_non_exhaustive()
    }
}

impl Provider for Anthropic {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let retries = request.retry_attempts;
        let request = crate::api_request::ApiRequest::from(request);
        let provider = self.clone();
        let body = body(&request).to_string();
        let model = request.model;
        let thread = request.thread;
        stream::spawn(cancel, self.service.retry, retries, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let model = model.clone();
            let body = body.clone();
            async move {
                let api_key = provider
                    .service
                    .credential
                    .key(&provider.service.base_url)
                    .await?;
                open(
                    provider
                        .model_request("/v1/messages", &model, thread, api_key.as_deref())?
                        .body(body),
                )
                .await
            }
        })
    }
}

/// Manda o request e abre a leitura da resposta, ou devolve a falha da resposta de erro.
async fn open(http: reqwest::RequestBuilder) -> Result<SseAttempt<events::Messages>, Failure> {
    http::open(http, events::Messages::default(), error_response).await
}

/// Lê a resposta JSON de um request, com a classificação de falhas da Anthropic.
async fn json<T: DeserializeOwned>(http: reqwest::RequestBuilder) -> Result<T, Failure> {
    http::json(http, "da Anthropic", error_response).await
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
/// em que aparecem. A política de cache põe os marcadores ([`PromptCache`]).
fn body(request: &ApiRequest) -> Value {
    let top = match request.prompt_cache {
        Some(
            cache @ PromptCache {
                mode: CacheMode::Top,
                ..
            },
        ) => Some(cache.marker()),
        _ => None,
    };
    let (system, mut messages) = conversation(request);
    if let Some(NativeCompaction::Anthropic { content }) = &request.compacted {
        open_with_compaction(&mut messages, content);
    }
    if let Some(
        cache @ PromptCache {
            mode: CacheMode::Explicit,
            ..
        },
    ) = request.prompt_cache
    {
        mark_last_block(&mut messages, cache.marker());
    }
    let mut body = json!({
        "model": request.model,
        "max_tokens": request.max_output_tokens,
        "stream": true,
        "messages": messages,
    });
    if !system.is_empty() {
        let text = system.join("\n\n");
        body["system"] = match &top {
            Some(marker) => json!([{ "type": "text", "text": text, "cache_control": marker }]),
            None => Value::String(text),
        };
    }
    add_thinking(&mut body, request.thinking);
    // A API recusa `tool_choice` sem tools.
    if !request.tools.is_empty() {
        body["tools"] = Value::Array(tools(request, top.as_ref()));
        body["tool_choice"] = json!({ "type": request.tool_choice.as_str() });
    }
    if let Some(tokens) = request.compact_at {
        body["context_management"] = context_management(tokens);
    }
    if let Some(marker) = top {
        body["cache_control"] = marker;
    }
    body
}

/// Os textos do `system` (o system prompt e as mensagens de sistema do transcript) e as outras
/// mensagens no formato da API.
fn conversation(request: &ApiRequest) -> (Vec<&str>, Vec<Value>) {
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
    (system, messages)
}

/// O raciocínio que o request pede. O thinking pede o resumo: nos Claude 5, sem `display`, o
/// raciocínio chega vazio (F27).
fn add_thinking(body: &mut Value, thinking: Thinking) {
    match thinking {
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
}

/// As definições das tools, com o marcador de topo na última. `eager_input_streaming` fica de
/// fora (F14).
fn tools(request: &ApiRequest, top: Option<&Value>) -> Vec<Value> {
    let mut tools: Vec<Value> = request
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
    if let (Some(marker), Some(last)) = (top, tools.last_mut()) {
        last["cache_control"] = marker.clone();
    }
    tools
}

/// Põe o marcador explícito no último bloco da última mensagem que aceita um: a API não aceita
/// marcador num bloco de raciocínio.
fn mark_last_block(messages: &mut [Value], marker: Value) {
    let last = messages
        .last_mut()
        .and_then(|message| message["content"].as_array_mut())
        .and_then(|content| {
            content.iter_mut().rfind(|block| {
                !matches!(
                    block["type"].as_str(),
                    Some("thinking" | "redacted_thinking")
                )
            })
        });
    if let Some(block) = last {
        block["cache_control"] = marker;
    }
}

/// Põe o bloco `compaction` no começo das mensagens: no começo da resposta que veio depois dele,
/// ou numa mensagem do assistente só com ele quando as mensagens começam pela pessoa. A API
/// ignora o que vem antes do bloco.
fn open_with_compaction(messages: &mut Vec<Value>, summary: &str) {
    let block = json!({ "type": "compaction", "content": summary });
    match messages.first_mut() {
        Some(first) if first["role"] == "assistant" => {
            if let Some(content) = first["content"].as_array_mut() {
                content.insert(0, block);
            }
        }
        _ => messages.insert(0, json!({ "role": "assistant", "content": [block] })),
    }
}

/// O pedido da compactação nativa quando a entrada chegar a `tokens`, com o pedido de resumo do
/// Trama no lugar do padrão da API.
fn context_management(tokens: u64) -> Value {
    json!({ "edits": [{
        "type": "compact_20260112",
        "trigger": { "type": "input_tokens", "value": tokens.max(MIN_COMPACTION_TRIGGER) },
        "instructions": crate::COMPACTION_PROMPT,
    }] })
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
        ContentBlock::Image { media_type, data } => json!({
            "type": "image",
            "source": { "type": "base64", "media_type": media_type, "data": data },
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

/// A categoria de um erro da API pelo `error.type` e, no pedido inválido, pela mensagem.
fn category(error: &events::ApiError) -> FailureCategory {
    match error.kind.as_str() {
        "invalid_request_error" => invalid_request(error),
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

fn invalid_request(error: &events::ApiError) -> FailureCategory {
    match failure::prompt_too_long(&error.message) {
        Some(tokens) => FailureCategory::PromptTooLong {
            tokens: Some(tokens),
        },
        None if error
            .message
            .starts_with("Your credit balance is too low to access the Anthropic API.") =>
        {
            FailureCategory::BillingOrQuota
        }
        None => FailureCategory::InvalidRequest,
    }
}
