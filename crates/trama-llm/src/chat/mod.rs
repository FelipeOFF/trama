//! A Chat Completions, a API dos serviços compatíveis com a OpenAI: o OpenRouter e os providers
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
use trama_core::{FailureCategory, ThreadId};

use crate::auth::Auth;
use crate::headers::{Headers, InvalidHeader};
use crate::openai::failure;
use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Model, Request, RetryPolicy};

/// Um serviço que fala Chat Completions.
#[derive(Clone)]
pub(crate) struct ChatCompletions {
    /// O nome do provider, para as mensagens de falha.
    name: String,
    auth: Auth,
    /// O endereço base, com a versão quando o serviço tem uma (`…/v1`).
    base_url: String,
    headers: Headers,
    client: reqwest::Client,
    retry: RetryPolicy,
    /// Se o orçamento de raciocínio vai no request, como no Copilot.
    thinking_budget: bool,
}

impl ChatCompletions {
    pub(crate) fn new(name: impl Into<String>, base_url: impl Into<String>, auth: Auth) -> Self {
        ChatCompletions {
            name: name.into(),
            auth,
            base_url: base_url.into(),
            headers: Headers::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            retry: RetryPolicy::default(),
            thinking_budget: false,
        }
    }

    /// Manda o orçamento de raciocínio do request em `thinking_budget`.
    pub(crate) fn send_thinking_budget(&mut self) {
        self.thinking_budget = true;
    }

    pub(crate) fn set_auth(&mut self, auth: Auth) {
        self.auth = auth;
    }

    pub(crate) fn add_header(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        self.headers.push(name, value)
    }

    pub(crate) fn set_base_url(&mut self, base_url: String) {
        self.base_url = base_url;
    }

    pub(crate) fn set_connect_timeout(&mut self, connect_timeout: Duration) {
        self.client = crate::http::client(connect_timeout);
    }

    pub(crate) fn set_retry(&mut self, retry: RetryPolicy) {
        self.retry = retry;
    }

    /// Um request a um caminho da API, como `/chat/completions`, com os headers extras da thread
    /// `session` e a chave quando há uma.
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        session: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> reqwest::RequestBuilder {
        let url = format!("{}{path}", self.base_url.trim_end_matches('/'));
        let http = self
            .headers
            .apply(self.client.request(method, url), session);
        match api_key {
            Some(api_key) => http.bearer_auth(api_key.trim()),
            None => http,
        }
    }

    /// Os modelos da listagem `/models`, no formato da OpenAI: só o id.
    pub(crate) async fn models(&self) -> Result<Vec<Model>, Failure> {
        let listing: Listing<Listed> = self.get("/models").await?;
        Ok(listing
            .data
            .into_iter()
            .map(|listed| Model::new(listed.id))
            .collect())
    }

    /// Lê a resposta JSON de um GET: status fora de 2xx vira a falha classificada, e corpo
    /// ilegível, falha `Internal`.
    pub(crate) async fn get<T: DeserializeOwned>(&self, path: &str) -> Result<T, Failure> {
        let api_key = self.auth.key().await?;
        let http = self.request(reqwest::Method::GET, path, None, api_key.as_deref());
        let response = http.send().await.map_err(|error| stream::network(&error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(failure::error_response(response).await);
        }
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        serde_json::from_str(&body).map_err(|error| {
            Failure::new(
                FailureCategory::Internal,
                Some(status.as_u16()),
                format!("resposta ilegível de {}: {error}", self.name),
            )
        })
    }

    pub(crate) fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        let body = request::body(&request, self.thinking_budget).to_string();
        let session = request.session;
        stream::spawn(cancel, self.retry, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let body = body.clone();
            async move {
                let api_key = provider.auth.key().await?;
                let http = provider
                    .request(
                        reqwest::Method::POST,
                        "/chat/completions",
                        session,
                        api_key.as_deref(),
                    )
                    .header("content-type", "application/json")
                    .body(body);
                let response = http.send().await.map_err(|error| stream::network(&error))?;
                if response.status().is_success() {
                    Ok(SseAttempt::new(response, events::Chat::new(provider.name)))
                } else {
                    Err(failure::error_response(response).await)
                }
            }
        })
    }
}

/// Uma listagem no formato da OpenAI.
#[derive(Debug, Deserialize)]
pub(crate) struct Listing<T> {
    pub(crate) data: Vec<T>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    id: String,
}
