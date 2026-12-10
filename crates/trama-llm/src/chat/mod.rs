//! A Chat Completions, a API dos serviços compatíveis com a `OpenAI`: o `OpenRouter` e os providers
//! custom (F17).
//!
//! Não é um provider sozinho: quem fala Chat Completions monta um [`ChatCompletions`] com o
//! endereço, a chave e os headers dele.

mod events;
mod request;

use std::time::Duration;

use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;

use crate::headers::InvalidHeader;
use crate::http::{self, Service};
use crate::openai::failure;
use crate::request_credential::RequestCredential;
use crate::stream;
use crate::{EventStream, Failure, Model, Request, RetryPolicy};

/// Um serviço que fala Chat Completions.
#[derive(Clone)]
pub struct ChatCompletions {
    /// O nome do provider, para as mensagens de falha.
    name: String,
    service: Service,
    /// O que o corpo leva além do request.
    options: request::BodyOptions,
    /// Fields the body carries as they are, as the `OpenRouter`'s provider routing (#228).
    extra: serde_json::Map<String, serde_json::Value>,
}

impl ChatCompletions {
    pub(crate) fn new(
        name: impl Into<String>,
        base_url: impl Into<String>,
        credential: RequestCredential,
    ) -> Self {
        Self::with_service(name.into(), Service::new(base_url, credential))
    }

    pub(crate) fn on_loopback(name: String, port: u16) -> Self {
        let client = http::Client::new(
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(http::CONNECT_TIMEOUT),
        );
        Self::with_service(
            name,
            Service::with_client(
                format!("http://localhost:{port}/v1"),
                RequestCredential::None,
                client,
            ),
        )
    }

    fn with_service(name: String, service: Service) -> Self {
        Self {
            name,
            service,
            options: request::BodyOptions::default(),
            extra: serde_json::Map::new(),
        }
    }

    /// Puts the field in the body of every request, in place of the one the body had.
    pub(crate) fn set_body_field(&mut self, name: &str, value: serde_json::Value) {
        self.extra.insert(name.to_owned(), value);
    }

    /// Manda o orçamento de raciocínio do request em `thinking_budget`.
    pub(crate) const fn send_thinking_budget(&mut self) {
        self.options.thinking_budget = true;
    }

    /// Põe os marcadores da política de cache do request no corpo, em partes de conteúdo.
    pub(crate) const fn send_cache_markers(&mut self) {
        self.options.cache_markers = true;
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

    pub(crate) fn set_base_url(&mut self, base_url: String) {
        self.service.base_url = base_url;
    }

    pub(crate) fn set_connect_timeout(&mut self, connect_timeout: Duration) {
        self.service.set_connect_timeout(connect_timeout);
    }

    pub(crate) const fn set_retry(&mut self, retry: RetryPolicy) {
        self.service.retry = retry;
    }

    /// Os modelos da listagem `/models`, no formato da `OpenAI`: só o id.
    pub(crate) async fn models(&self) -> Result<Vec<Model>, Failure> {
        let listing: Listing<Listed> = self.get("/models").await?;
        Ok(listing
            .data
            .into_iter()
            .map(|listed| Model::new(listed.id))
            .collect())
    }

    /// Lê a resposta JSON de um GET, com a classificação de falhas da `OpenAI`.
    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Failure> {
        let api_key = self.service.credential.key(&self.service.base_url).await?;
        let http =
            self.service
                .bearer_request(reqwest::Method::GET, path, None, api_key.as_deref());
        http::json(http?, &format!("de {}", self.name), failure::error_response).await
    }

    pub(crate) fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let retries = request.retry_attempts;
        let request = crate::api_request::ApiRequest::from(request);
        let provider = self.clone();
        let mut body = request::body(&request, self.options);
        if let Some(fields) = body.as_object_mut() {
            fields.extend(self.extra.clone());
        }
        let body = body.to_string();
        let thread = request.thread;
        stream::spawn(cancel, self.service.retry, retries, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let body = body.clone();
            async move {
                let api_key = provider
                    .service
                    .credential
                    .key(&provider.service.base_url)
                    .await?;
                let http = provider
                    .service
                    .bearer_request(
                        reqwest::Method::POST,
                        "/chat/completions",
                        thread,
                        api_key.as_deref(),
                    )?
                    .header("content-type", "application/json")
                    .body(body);
                let mapper = events::Chat::new(provider.name);
                http::open(http, mapper, failure::error_response).await
            }
        })
    }
}

/// Uma listagem no formato da `OpenAI`.
#[derive(Debug, Deserialize)]
pub struct Listing<T> {
    pub(crate) data: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    id: String,
}
