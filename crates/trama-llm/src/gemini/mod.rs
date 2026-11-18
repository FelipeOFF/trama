//! O provider Google Gemini pelo `streamGenerateContent` em SSE.

mod events;
mod models;
mod request;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;
use trama_core::FailureCategory;

use crate::credentials::{self, Credentials, ProviderId};
use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Model, ModelsFuture, Provider, Request, RetryPolicy, failure};

/// O endereço base da API do Gemini.
pub const DEFAULT_BASE_URL: &str = "https://generativelanguage.googleapis.com";

/// O `reason` do `ErrorInfo` de uma chave recusada.
const API_KEY_INVALID: &str = "API_KEY_INVALID";

/// O começo da mensagem de uma chave recusada.
const KEY_NOT_VALID: &str = "API key not valid.";

/// O Gemini, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct Gemini {
    auth: Auth,
    base_url: String,
    client: reqwest::Client,
    retry: RetryPolicy,
}

/// De onde vem a chave de cada request.
#[derive(Clone)]
enum Auth {
    /// A chave que quem chamou passou.
    Key(String),
    /// A chave resolvida a cada request: `GEMINI_API_KEY`, senão a guardada.
    Credentials(Arc<Credentials>),
}

impl Gemini {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Gemini::with_auth(Auth::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `GEMINI_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Gemini::with_auth(Auth::Credentials(credentials))
    }

    fn with_auth(auth: Auth) -> Self {
        Gemini {
            auth,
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

    /// A chave do request: a que quem chamou passou, ou a resolvida nas credenciais.
    async fn api_key(&self) -> Result<String, Failure> {
        match &self.auth {
            Auth::Key(key) => Ok(key.clone()),
            Auth::Credentials(credentials) => {
                credentials::api_key(credentials.clone(), ProviderId::Google).await
            }
        }
    }

    /// O endereço de um caminho da API, como `/v1beta/models`.
    fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    /// O POST do stream de um modelo.
    fn stream_request(&self, model: &str, api_key: &str) -> reqwest::RequestBuilder {
        let url = self.url(&format!(
            "/v1beta/models/{model}:streamGenerateContent?alt=sse"
        ));
        self.client
            .post(url)
            .header("x-goog-api-key", api_key.trim())
            .header("content-type", "application/json")
    }
}

impl Gemini {
    /// Todos os modelos da listagem, página por página.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let api_key = self.api_key().await?;
        let mut models = Vec::new();
        let mut token: Option<String> = None;
        loop {
            let mut url = reqwest::Url::parse(&self.url("/v1beta/models")).map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("endereço inválido do Gemini: {error}"),
                )
            })?;
            url.query_pairs_mut().append_pair("pageSize", "1000");
            if let Some(token) = &token {
                url.query_pairs_mut().append_pair("pageToken", token);
            }
            let http = self
                .client
                .get(url)
                .header("x-goog-api-key", api_key.trim())
                .header("accept", "application/json");
            let page: models::Page = json(http).await?;
            models.extend(
                page.models
                    .into_iter()
                    .filter_map(models::Listed::into_model),
            );
            match page.next_page_token.filter(|token| !token.is_empty()) {
                Some(next) => token = Some(next),
                None => return Ok(models),
            }
        }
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
            format!("resposta ilegível do Gemini: {error}"),
        )
    })
}

impl fmt::Debug for Gemini {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("Gemini")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Provider for Gemini {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        let body = request::body(&request).to_string();
        let model = request.model;
        stream::spawn(cancel, self.retry, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let model = model.clone();
            let body = body.clone();
            async move {
                let api_key = provider.api_key().await?;
                open(provider.stream_request(&model, &api_key).body(body)).await
            }
        })
    }
}

/// Manda o request e abre a leitura da resposta, ou devolve a falha da resposta de erro.
async fn open(
    http: reqwest::RequestBuilder,
) -> Result<SseAttempt<events::GenerateContent>, Failure> {
    let response = http.send().await.map_err(|error| stream::network(&error))?;
    if response.status().is_success() {
        Ok(SseAttempt::new(
            response,
            events::GenerateContent::default(),
        ))
    } else {
        Err(error_response(response).await)
    }
}

/// A falha de uma resposta com status de erro (F08), como na referência: a chave inválida é
/// `Authentication`, e o resto segue o status HTTP, com a mensagem do corpo. O corpo cortado é
/// erro de rede.
async fn error_response(response: reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    let retry_after = failure::retry_after(response.headers());
    let body = match response.text().await {
        Ok(body) => body,
        Err(error) => return stream::network(&error),
    };
    let (message, key_rejected) = match events::api_error(&body) {
        Some(error) => {
            let rejected = error
                .details
                .iter()
                .any(|detail| detail.reason.as_deref() == Some(API_KEY_INVALID));
            (error.message, rejected)
        }
        None => (body, false),
    };
    let category = if status == 400 && (key_rejected || message.starts_with(KEY_NOT_VALID)) {
        FailureCategory::Authentication
    } else {
        failure::from_http_status(status, &message)
    };
    let mut failure = Failure::new(category, Some(status), message);
    failure.retry_after = retry_after;
    failure
}
