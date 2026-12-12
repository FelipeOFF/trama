//! O cliente HTTP dos providers e o que os adapters de API dividem: o serviço com a credencial, o
//! endereço, os headers extras e o retry, e a leitura das respostas.

use std::future::Future;
use std::time::Duration;

use serde::de::DeserializeOwned;
use trama_core::{FailureCategory, ThreadId};

use crate::headers::{Headers, InvalidHeader};
use crate::request_credential::RequestCredential;
use crate::stream::{self, SseAttempt, SseMapper};
use crate::{Failure, RetryPolicy};

/// Quanto o cliente espera a conexão abrir (F06). Não há timeout de inatividade no stream: uma
/// conexão parada termina pelo cancelamento.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// Um cliente HTTP que desiste da conexão que não abre em `connect_timeout`; a falha chega como
/// erro de rede.
pub fn client(connect_timeout: Duration) -> Client {
    Client::new(reqwest::Client::builder().connect_timeout(connect_timeout))
}

/// Preserva os construtores dos providers; falha de configuração chega no primeiro request.
#[derive(Debug, Clone)]
pub struct Client(Result<reqwest::Client, std::sync::Arc<reqwest::Error>>);

#[derive(Debug)]
pub enum RequestError {
    Build(std::sync::Arc<reqwest::Error>),
    Send(reqwest::Error),
}

impl std::ops::Deref for RequestError {
    type Target = reqwest::Error;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Build(error) => error,
            Self::Send(error) => error,
        }
    }
}

impl From<reqwest::Error> for RequestError {
    fn from(error: reqwest::Error) -> Self {
        Self::Send(error)
    }
}

impl From<RequestError> for Failure {
    fn from(error: RequestError) -> Self {
        stream::network(&error)
    }
}

impl Client {
    pub fn new(builder: reqwest::ClientBuilder) -> Self {
        Self(builder.build().map_err(std::sync::Arc::new))
    }

    pub fn request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
    ) -> Result<reqwest::RequestBuilder, RequestError> {
        let client = self
            .0
            .as_ref()
            .map_err(|error| RequestError::Build(error.clone()))?;
        Ok(client.request(method, url))
    }

    pub fn get(&self, url: impl reqwest::IntoUrl) -> Result<reqwest::RequestBuilder, RequestError> {
        self.request(reqwest::Method::GET, url)
    }

    pub fn post(
        &self,
        url: impl reqwest::IntoUrl,
    ) -> Result<reqwest::RequestBuilder, RequestError> {
        self.request(reqwest::Method::POST, url)
    }
}

/// O serviço de uma API de modelo: de onde vem a chave, o endereço base, os headers extras de
/// todo request, o cliente e a política de retry do stream.
#[derive(Clone)]
pub struct Service {
    pub(crate) credential: RequestCredential,
    /// O endereço base; nas APIs que têm a versão no endereço, já com ela (`…/v1`).
    pub(crate) base_url: String,
    pub(crate) headers: Headers,
    pub(crate) client: Client,
    pub(crate) retry: RetryPolicy,
}

impl Service {
    /// O serviço em `base_url`, sem headers extras, com o timeout de conexão e o retry padrão.
    pub(crate) fn new(base_url: impl Into<String>, credential: RequestCredential) -> Self {
        Self::with_client(base_url, credential, client(CONNECT_TIMEOUT))
    }

    pub(crate) fn with_client(
        base_url: impl Into<String>,
        credential: RequestCredential,
        client: Client,
    ) -> Self {
        Self {
            credential,
            base_url: base_url.into(),
            headers: Headers::default(),
            client,
            retry: RetryPolicy::default(),
        }
    }

    pub(crate) fn add_header(&mut self, name: &str, value: &str) -> Result<(), InvalidHeader> {
        self.headers.push(name, value)
    }

    pub(crate) fn set_connect_timeout(&mut self, connect_timeout: Duration) {
        self.client = client(connect_timeout);
    }

    /// O endereço de um caminho da API, como `/models`.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim_end_matches('/'))
    }

    /// Um request a `url`, com os headers extras da `thread`.
    pub(crate) fn request(
        &self,
        method: reqwest::Method,
        url: impl reqwest::IntoUrl,
        thread: Option<ThreadId>,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        Ok(self
            .headers
            .apply(self.client.request(method, url)?, thread)?)
    }

    /// Um request a um caminho da API, com os headers extras da `thread` e a chave como bearer,
    /// quando há uma.
    pub(crate) fn bearer_request(
        &self,
        method: reqwest::Method,
        path: &str,
        thread: Option<ThreadId>,
        api_key: Option<&str>,
    ) -> Result<reqwest::RequestBuilder, Failure> {
        let http = self.request(method, self.url(path), thread)?;
        Ok(match api_key {
            Some(api_key) => http.bearer_auth(api_key.trim()),
            None => http,
        })
    }
}

/// Manda o request e lê a resposta JSON: status fora de 2xx vira a falha de `error_response`, e o
/// corpo que não é o JSON esperado, falha `Internal`. `source` diz de onde veio a resposta na
/// mensagem, como `da Anthropic`.
pub async fn json<T, E, F>(
    http: reqwest::RequestBuilder,
    source: &str,
    error_response: E,
) -> Result<T, Failure>
where
    T: DeserializeOwned,
    E: FnOnce(reqwest::Response) -> F,
    F: Future<Output = Failure>,
{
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
            format!("resposta ilegível {source}: {error}"),
        )
    })
}

/// Manda o request e abre a leitura do corpo SSE com `mapper`, ou devolve a falha de
/// `error_response` para o status de erro.
pub async fn open<M, E, F>(
    http: reqwest::RequestBuilder,
    mapper: M,
    error_response: E,
) -> Result<SseAttempt<M>, Failure>
where
    M: SseMapper,
    E: FnOnce(reqwest::Response) -> F,
    F: Future<Output = Failure>,
{
    let response = http.send().await.map_err(|error| stream::network(&error))?;
    if response.status().is_success() {
        Ok(SseAttempt::new(response, mapper))
    } else {
        Err(error_response(response).await)
    }
}
