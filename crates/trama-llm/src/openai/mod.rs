//! O provider OpenAI pela Responses API, por WebSocket numa thread e por SSE no resto (F23).
//!
//! O corpo do request ([`request`]) e a tradução dos eventos ([`events`]) não dependem do
//! transporte: o WebSocket manda o mesmo corpo e passa os eventos pelo mesmo mapper.

mod events;
mod failure;
mod request;
mod websocket;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::HeaderMap;
use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, ThreadId};

use crate::credentials::{self, Credentials, ProviderId};
use crate::stream::{self, Attempt, SseAttempt, Step};
use crate::{EventStream, Failure, Intent, Model, ModelsFuture, Provider, Request, RetryPolicy};
use websocket::{WebSocket, WsAttempt};

/// O endereço base da API da OpenAI, com a versão.
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// O endereço do WebSocket da Responses. Não segue o endereço base, como na referência.
pub const DEFAULT_WEBSOCKET_URL: &str = "wss://api.openai.com/v1/responses";

/// A variável de ambiente que desliga o WebSocket quando está definida, com qualquer valor.
pub const DISABLE_WEBSOCKET_VARIABLE: &str = "TRAMA_DISABLE_OPENAI_WEBSOCKET";

/// Lê uma variável de ambiente.
type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A OpenAI, com uma chave de API e um endereço base.
///
/// Numa thread, o request vai por WebSocket; se ele falhar antes do primeiro evento, o mesmo
/// request vai por SSE. O resumo, a mensagem de commit e o request sem thread vão por SSE, e
/// todos vão com [`DISABLE_WEBSOCKET_VARIABLE`] definida.
#[derive(Clone)]
pub struct OpenAi {
    auth: Auth,
    base_url: String,
    client: reqwest::Client,
    connect_timeout: Duration,
    retry: RetryPolicy,
    websocket: Option<WebSocket>,
    env: EnvLookup,
}

/// De onde vem a chave de cada request.
#[derive(Clone)]
enum Auth {
    /// A chave que quem chamou passou.
    Key(String),
    /// A chave resolvida a cada request: a variável de ambiente, senão a guardada.
    Credentials(Arc<Credentials>),
}

impl OpenAi {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        OpenAi::with_auth(Auth::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `OPENAI_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        OpenAi::with_auth(Auth::Credentials(credentials))
    }

    fn with_auth(auth: Auth) -> Self {
        OpenAi {
            auth,
            base_url: DEFAULT_BASE_URL.to_owned(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            connect_timeout: crate::http::CONNECT_TIMEOUT,
            retry: RetryPolicy::default(),
            websocket: Some(WebSocket::new(
                DEFAULT_WEBSOCKET_URL,
                crate::http::CONNECT_TIMEOUT,
            )),
            env: Arc::new(|name| {
                std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
            }),
        }
    }

    /// Troca o endereço base, que já leva a versão (`…/v1`), para um proxy ou o servidor local
    /// dos testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self
    }

    /// Troca o endereço do WebSocket (`wss://…/responses`), para um proxy ou o servidor local dos
    /// testes. Liga o WebSocket, se estava desligado.
    pub fn with_websocket_url(mut self, url: impl Into<String>) -> Self {
        self.websocket = Some(WebSocket::new(url, self.connect_timeout));
        self
    }

    /// Desliga o WebSocket: todo request vai por SSE, como num backend que só fala HTTP.
    pub fn without_websocket(mut self) -> Self {
        self.websocket = None;
        self
    }

    /// Lê as variáveis de ambiente com `lookup`, no lugar das do processo. A
    /// [`DISABLE_WEBSOCKET_VARIABLE`] é lida a cada request.
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.env = Arc::new(lookup);
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.client = crate::http::client(connect_timeout);
        self.connect_timeout = connect_timeout;
        self.websocket = self
            .websocket
            .map(|websocket| websocket.with_connect_timeout(connect_timeout));
        self
    }

    /// Troca a política de retry.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.retry = retry;
        self
    }

    /// O WebSocket e a thread do request, quando ele vai por WebSocket.
    fn websocket_for(&self, request: &Request) -> Option<(WebSocket, ThreadId)> {
        let thread = request.session?;
        let skipped_intent = matches!(request.intent, Intent::Summary | Intent::CommitMessage);
        if skipped_intent || (self.env)(DISABLE_WEBSOCKET_VARIABLE).is_some() {
            return None;
        }
        Some((self.websocket.clone()?, thread))
    }

    /// A chave do request: a que quem chamou passou, ou a resolvida nas credenciais.
    async fn api_key(&self) -> Result<String, Failure> {
        match &self.auth {
            Auth::Key(key) => Ok(key.clone()),
            Auth::Credentials(credentials) => {
                credentials::api_key(credentials.clone(), ProviderId::OpenAi).await
            }
        }
    }

    /// Um request a um caminho da API, como `/responses`, com a chave.
    fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        api_key: &str,
    ) -> reqwest::RequestBuilder {
        let url = format!("{}{path}", self.base_url.trim_end_matches('/'));
        self.client.request(method, url).bearer_auth(api_key.trim())
    }

    /// Os modelos da listagem `/models`. Ela só traz o id: o resto fica no padrão de
    /// [`Model::new`].
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let api_key = self.api_key().await?;
        let http = self.request(reqwest::Method::GET, "/models", &api_key);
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
            .field("websocket", &self.websocket)
            .finish_non_exhaustive()
    }
}

impl Provider for OpenAi {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        let body = request::body(&request);
        let websocket = self
            .websocket_for(&request)
            .map(|(websocket, thread)| (websocket, thread, websocket::response_create(&body)));
        let body = body.to_string();
        stream::spawn_with(cancel, self.retry, not_found, move || {
            // Cada tentativa resolve a chave de novo e monta o request do zero.
            let provider = provider.clone();
            let body = body.clone();
            let websocket = websocket.clone();
            async move {
                let api_key = provider.api_key().await?;
                if let Some((websocket, thread, message)) = websocket {
                    match websocket
                        .open(thread, &api_key, HeaderMap::new(), &message)
                        .await
                    {
                        Ok(attempt) => return Ok(Transport::WebSocket(attempt)),
                        // A credencial recusada no WebSocket seria recusada no SSE também.
                        Err(failure) if failure.category == FailureCategory::Authentication => {
                            return Err(failure);
                        }
                        Err(_) => {}
                    }
                }
                let http = provider
                    .request(reqwest::Method::POST, "/responses", &api_key)
                    .header("content-type", "application/json")
                    .body(body);
                open(http).await.map(Transport::Sse)
            }
        })
    }
}

/// O transporte de uma tentativa.
enum Transport {
    WebSocket(WsAttempt),
    Sse(SseAttempt<events::Responses>),
}

impl Attempt for Transport {
    async fn next(&mut self) -> Step {
        match self {
            Transport::WebSocket(attempt) => attempt.next().await,
            Transport::Sse(attempt) => attempt.next().await,
        }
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
