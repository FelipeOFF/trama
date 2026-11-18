//! O provider OpenAI pela Responses API em SSE.
//!
//! O corpo do request ([`request`]) e a tradução dos eventos ([`events`]) não dependem do
//! transporte: o WebSocket manda o mesmo corpo e passa os eventos pelo mesmo mapper (F23).

mod events;
pub(crate) mod failure;
mod request;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, ThreadId};

use crate::auth::Auth;
use crate::credentials::{Credentials, ProviderId};
use crate::headers::{Headers, InvalidHeader};
use crate::retry::{self, Transient};
use crate::stream::{self, SseAttempt};
use crate::{EventStream, Failure, Model, ModelsFuture, Provider, Request, RetryPolicy};

/// O endereço base da API da OpenAI, com a versão.
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// A OpenAI, com uma chave de API e um endereço base.
#[derive(Clone)]
pub struct OpenAi {
    auth: Auth,
    base_url: String,
    /// Os headers extras de um provider custom na Responses.
    headers: Headers,
    client: reqwest::Client,
    retry: RetryPolicy,
    /// As falhas que repetem além das da regra comum: o 404, só na OpenAI (F03).
    transient: Transient,
}

impl OpenAi {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        OpenAi::with_auth(Auth::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `OPENAI_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        OpenAi::with_auth(Auth::Credentials(credentials, ProviderId::OpenAi))
    }

    fn with_auth(auth: Auth) -> Self {
        OpenAi {
            auth,
            base_url: DEFAULT_BASE_URL.to_owned(),
            headers: Headers::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            retry: RetryPolicy::default(),
            transient: not_found,
        }
    }

    /// Um serviço que fala a Responses fora da OpenAI, como um provider custom: sem o 404 entre
    /// as falhas que repetem.
    pub(crate) fn compatible(base_url: String, auth: Auth) -> Self {
        OpenAi {
            transient: retry::no_more,
            ..OpenAi::with_auth(auth).with_base_url(base_url)
        }
    }

    pub(crate) fn set_auth(&mut self, auth: Auth) {
        self.auth = auth;
    }

    pub(crate) fn add_header(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        self.headers.push(name, value)
    }

    /// Troca o endereço base, que já leva a versão (`…/v1`), para um proxy ou o servidor local
    /// dos testes.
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

    /// Um request a um caminho da API, como `/responses`, com os headers extras da thread
    /// `session` e a chave, quando há uma.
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

    /// Os modelos da listagem `/models`. Ela só traz o id: o resto fica no padrão de
    /// [`Model::new`].
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let api_key = self.auth.key().await?;
        let http = self.request(reqwest::Method::GET, "/models", None, api_key.as_deref());
        let response = http.send().await.map_err(|error| stream::network(&error))?;
        let status = response.status();
        if !status.is_success() {
            return Err(failure::error_response(response).await);
        }
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        let listing: Listing = serde_json::from_str(&body).map_err(|error| {
            Failure::new(
                FailureCategory::Internal,
                Some(status.as_u16()),
                format!("resposta ilegível da OpenAI: {error}"),
            )
        })?;
        Ok(listing
            .data
            .into_iter()
            .map(|listed| Model::new(listed.id))
            .collect())
    }
}

/// A listagem de modelos.
#[derive(Debug, Deserialize)]
struct Listing {
    data: Vec<Listed>,
}

#[derive(Debug, Deserialize)]
struct Listed {
    id: String,
}

impl fmt::Debug for OpenAi {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("OpenAi")
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Provider for OpenAi {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        let body = request::body(&request).to_string();
        let session = request.session;
        stream::spawn_with(cancel, self.retry, self.transient, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let body = body.clone();
            async move {
                let api_key = provider.auth.key().await?;
                let http = provider
                    .request(
                        reqwest::Method::POST,
                        "/responses",
                        session,
                        api_key.as_deref(),
                    )
                    .header("content-type", "application/json")
                    .body(body);
                open(http).await
            }
        })
    }
}

/// O 404 da OpenAI conta como temporário, como na referência (F03).
fn not_found(failure: &Failure) -> bool {
    failure.status == Some(404)
}

/// Manda o request e abre a leitura da resposta, ou devolve a falha da resposta de erro.
async fn open(http: reqwest::RequestBuilder) -> Result<SseAttempt<events::Responses>, Failure> {
    let response = http.send().await.map_err(|error| stream::network(&error))?;
    if response.status().is_success() {
        Ok(SseAttempt::new(response, events::Responses::default()))
    } else {
        Err(failure::error_response(response).await)
    }
}
