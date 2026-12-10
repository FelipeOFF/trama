//! O provider `OpenAI` pela Responses API, por WebSocket numa thread e por SSE no resto (F23).
//!
//! O corpo do request ([`request`]) e a tradução dos eventos ([`events`]) não dependem do
//! transporte: o WebSocket manda o mesmo corpo e passa os eventos pelo mesmo mapper.

pub(crate) mod catalog;
mod events;
pub(crate) mod failure;
mod request;
mod websocket;

pub(crate) use request::Dialect;

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, ThreadId};

use crate::credentials::{Credentials, ProviderId};
use crate::headers::InvalidHeader;
use crate::http::{self, Service};
use crate::request_credential::{Bearer, RequestCredential};
use crate::retry::{self, Transient};
use crate::stream::{self, Attempt, SseAttempt, Step};
use crate::{EventStream, Failure, Intent, Model, ModelsFuture, Provider, Request, RetryPolicy};
use websocket::{WebSocket, WsAttempt};

/// O endereço base da API da `OpenAI`, com a versão.
pub const DEFAULT_BASE_URL: &str = "https://api.openai.com/v1";

/// O endereço do WebSocket da Responses. Não segue o endereço base, como na referência.
pub const DEFAULT_WEBSOCKET_URL: &str = "wss://api.openai.com/v1/responses";

/// O endereço do backend do `ChatGPT`, de onde vem o catálogo com o raciocínio de cada modelo
/// (F30).
pub const CHATGPT_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

/// A variável de ambiente que desliga o WebSocket quando está definida, com qualquer valor.
pub const DISABLE_WEBSOCKET_VARIABLE: &str = "TRAMA_DISABLE_OPENAI_WEBSOCKET";

/// Lê uma variável de ambiente.
type EnvLookup = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

/// A `OpenAI`, com uma chave de API e um endereço base.
///
/// Numa thread, o request vai por WebSocket; se ele falhar antes do primeiro evento, o mesmo
/// request vai por SSE. O resumo, a mensagem de commit e o request sem thread vão por SSE, e
/// todos vão com [`DISABLE_WEBSOCKET_VARIABLE`] definida.
#[derive(Clone)]
pub struct OpenAi {
    service: Service,
    connect_timeout: Duration,
    /// As falhas que repetem além das da regra comum: o 404, só na `OpenAI` (F03).
    transient: Transient,
    /// O backend que recebe o corpo.
    dialect: Dialect,
    websocket: Option<WebSocket>,
    /// O backend do `ChatGPT`, com o catálogo de modelos. Só a `OpenAI` tem.
    catalog_url: Option<String>,
    /// Se os modelos aceitam tool call livre: os da `OpenAI` e do `ChatGPT`, não os de um serviço
    /// compatível.
    freeform_tools: bool,
    env: EnvLookup,
}

impl OpenAi {
    /// O provider no endereço padrão, com `api_key`.
    pub fn new(api_key: impl Into<String>) -> Self {
        Self::with_credential(RequestCredential::Key(api_key.into()))
    }

    /// O provider no endereço padrão, com a chave resolvida nas credenciais a cada request:
    /// `OPENAI_API_KEY`, senão a chave guardada.
    pub fn from_credentials(credentials: Arc<Credentials>) -> Self {
        Self::with_credential(RequestCredential::Credentials(
            credentials,
            ProviderId::OpenAi,
        ))
    }

    pub(crate) fn with_credential(credential: RequestCredential) -> Self {
        Self {
            service: Service::new(DEFAULT_BASE_URL, credential),
            connect_timeout: http::CONNECT_TIMEOUT,
            transient: not_found,
            dialect: Dialect::Api,
            websocket: Some(WebSocket::new(DEFAULT_WEBSOCKET_URL, http::CONNECT_TIMEOUT)),
            catalog_url: Some(CHATGPT_BASE_URL.to_owned()),
            freeform_tools: true,
            env: Arc::new(|name| {
                std::env::var_os(name).map(|value| value.to_string_lossy().into_owned())
            }),
        }
    }

    /// Um serviço que fala a Responses fora da `OpenAI`, como um provider custom: só por SSE e sem o
    /// 404 entre as falhas que repetem.
    pub(crate) fn compatible(base_url: String, credential: RequestCredential) -> Self {
        Self {
            transient: retry::no_more,
            // O WebSocket é só da OpenAI e do ChatGPT (F23).
            websocket: None,
            catalog_url: None,
            freeform_tools: false,
            ..Self::with_credential(credential).with_base_url(base_url)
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

    pub(crate) const fn set_dialect(&mut self, dialect: Dialect) {
        self.dialect = dialect;
    }

    /// Troca o endereço base, que já leva a versão (`…/v1`), para um proxy ou o servidor local
    /// dos testes.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.service.base_url = base_url.into();
        self
    }

    /// Troca o endereço do WebSocket (`wss://…/responses`), para um proxy ou o servidor local dos
    /// testes. Liga o WebSocket, se estava desligado.
    #[must_use]
    pub fn with_websocket_url(mut self, url: impl Into<String>) -> Self {
        self.websocket = Some(WebSocket::new(url, self.connect_timeout));
        self
    }

    /// Troca o endereço do backend do `ChatGPT` ([`CHATGPT_BASE_URL`]), de onde vem o catálogo de
    /// modelos, para um proxy ou o servidor local dos testes.
    #[must_use]
    pub fn with_catalog_url(mut self, url: impl Into<String>) -> Self {
        self.catalog_url = Some(url.into());
        self
    }

    /// Desliga o WebSocket: todo request vai por SSE, como num backend que só fala HTTP.
    #[must_use]
    pub fn without_websocket(mut self) -> Self {
        self.websocket = None;
        self
    }

    /// Lê as variáveis de ambiente com `lookup`, no lugar das do processo. A
    /// [`DISABLE_WEBSOCKET_VARIABLE`] é lida a cada request.
    #[must_use]
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.env = Arc::new(lookup);
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.service.set_connect_timeout(connect_timeout);
        self.connect_timeout = connect_timeout;
        self.websocket = self
            .websocket
            .map(|websocket| websocket.with_connect_timeout(connect_timeout));
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub const fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.service.retry = retry;
        self
    }

    /// O WebSocket e a thread do request, quando ele vai por WebSocket.
    fn websocket_for(
        &self,
        request: &crate::api_request::ApiRequest,
    ) -> Option<(WebSocket, ThreadId)> {
        let thread = request.thread?;
        let skipped_intent = matches!(request.intent, Intent::Summary | Intent::CommitMessage);
        if skipped_intent || (self.env)(DISABLE_WEBSOCKET_VARIABLE).is_some() {
            return None;
        }
        Some((self.websocket.clone()?, thread))
    }

    /// Lê a resposta JSON de um GET a um caminho da API, com a chave e os headers do provider,
    /// com a classificação de falhas da `OpenAI`. `name` é o nome do provider nas mensagens.
    pub(crate) async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        name: &str,
    ) -> Result<T, Failure> {
        let bearer = self
            .service
            .credential
            .bearer(&self.service.base_url)
            .await?;
        let key = bearer.as_ref().map(|bearer| bearer.key.as_str());
        let mut http = self
            .service
            .bearer_request(reqwest::Method::GET, path, None, key)?
            .header(ACCEPT, "application/json");
        if let Some(bearer) = &bearer {
            http = http.headers(bearer.headers.clone());
        }
        http::json(http, &format!("de {name}"), failure::error_response)
            .await
            .map_err(|failure| without_bearer(failure, key))
    }

    /// Os modelos da listagem `/models`, com as capacidades da tabela fixa e do catálogo do
    /// `ChatGPT`, porque a listagem só traz o id. Um modelo fora dos dois fica sem raciocínio.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let api_key = self.service.credential.key(&self.service.base_url).await?;
        let http =
            self.service
                .bearer_request(reqwest::Method::GET, "/models", None, api_key.as_deref());
        let listing: Listing = http::json(http?, "da OpenAI", failure::error_response).await?;
        let catalog = self.catalog(api_key.as_deref()).await;
        Ok(listing
            .data
            .into_iter()
            .map(|listed| self.offered(catalog::model(listed.id, &catalog)))
            .collect())
    }

    /// O modelo como o provider o oferece, com a tool call livre que ele aceita.
    fn offered(&self, model: Model) -> Model {
        Model {
            freeform_tools: self.freeform_tools,
            ..model
        }
    }

    /// O catálogo do backend do `ChatGPT`, pedido com a chave de API, como na referência. Sem ele
    /// (falha, demora ou sem chave), a lista fica vazia.
    async fn catalog(&self, api_key: Option<&str>) -> Vec<catalog::Listed> {
        let (Some(url), Some(api_key)) = (&self.catalog_url, api_key) else {
            return Vec::new();
        };
        catalog::fetch(&self.service.client, url, api_key, HeaderMap::new(), true)
            .await
            .unwrap_or_default()
    }

    /// Os modelos do catálogo que o próprio backend serve, a listagem inteira de um login por
    /// assinatura: pedido com o token e a conta do login e os headers do provider, sem tirar o
    /// que o catálogo marca como fora da API. A falha do catálogo é a da listagem.
    pub(crate) async fn backend_models(&self, bearer: Bearer) -> Result<Vec<Model>, Failure> {
        let mut headers = self.service.headers.map(None)?;
        headers.extend(bearer.headers);
        let service = &self.service;
        let listed = catalog::fetch(
            &service.client,
            &service.base_url,
            &bearer.key,
            headers,
            false,
        )
        .await?;
        Ok(listed
            .iter()
            .map(|listed| {
                // The fixed table, or else the catalog, gives the capabilities; the catalog gives
                // the name the subscription shows, as the reference.
                let mut model = catalog::fixed(&listed.slug).unwrap_or_else(|| listed.model());
                if let Some(name) = listed.display_name() {
                    name.clone_into(&mut model.display_name);
                }
                self.offered(model)
            })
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
            .field("base_url", &self.service.base_url)
            .field("websocket", &self.websocket)
            .finish_non_exhaustive()
    }
}

impl Provider for OpenAi {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let retries = request.retry_attempts;
        let request = crate::api_request::ApiRequest::from(request);
        let provider = self.clone();
        let body = request::body(&request, self.dialect);
        let thread = request.thread;
        let websocket = self
            .websocket_for(&request)
            .map(|(websocket, thread)| (websocket, thread, websocket::response_create(&body)));
        let body = body.to_string();
        stream::spawn_with(
            cancel,
            self.service.retry,
            retries,
            self.transient,
            move || {
                // Cada tentativa resolve a chave de novo e monta o request do zero.
                let provider = provider.clone();
                let body = body.clone();
                let websocket = websocket.clone();
                async move {
                    let bearer = provider
                        .service
                        .credential
                        .bearer(&provider.service.base_url)
                        .await?;
                    // O WebSocket só existe na OpenAI e no ChatGPT, que sempre têm chave.
                    if let (Some((websocket, thread, message)), Some(bearer)) = (websocket, &bearer)
                    {
                        let mut headers = provider.service.headers.map(Some(thread))?;
                        headers.extend(bearer.headers.clone());
                        match websocket.open(thread, &bearer.key, headers, &message).await {
                            Ok(attempt) => return Ok(Transport::WebSocket(attempt)),
                            // A credencial recusada no WebSocket seria recusada no SSE também.
                            Err(failure) if failure.category == FailureCategory::Authentication => {
                                return Err(failure);
                            }
                            Err(_) => {}
                        }
                    }
                    let mut http = provider
                        .service
                        .bearer_request(
                            reqwest::Method::POST,
                            "/responses",
                            thread,
                            bearer.as_ref().map(|bearer| bearer.key.as_str()),
                        )?
                        .header("content-type", "application/json")
                        .body(body);
                    let key = if let Some(bearer) = bearer {
                        http = http.headers(bearer.headers);
                        Some(bearer.key)
                    } else {
                        None
                    };
                    let attempt =
                        http::open(http, events::Responses::default(), failure::error_response)
                            .await
                            .map_err(|failure| without_bearer(failure, key.as_deref()))?;
                    Ok(Transport::Sse { attempt, key })
                }
            },
        )
    }
}

/// O transporte de uma tentativa.
enum Transport {
    WebSocket(WsAttempt),
    Sse {
        attempt: SseAttempt<events::Responses>,
        key: Option<String>,
    },
}

impl Attempt for Transport {
    async fn next(&mut self) -> Step {
        match self {
            Self::WebSocket(attempt) => attempt.next().await,
            Self::Sse { attempt, key } => match attempt.next().await {
                Step::Failed(failure) => Step::Failed(without_bearer(failure, key.as_deref())),
                step => step,
            },
        }
    }
}

/// O texto de erro pode vir da API e repetir o bearer que recebeu.
fn without_bearer(mut failure: Failure, key: Option<&str>) -> Failure {
    if let Some(key) = key.map(str::trim).filter(|key| !key.is_empty()) {
        failure.message = failure.message.replace(key, "[redacted]");
    }
    failure
}

/// O 404 da `OpenAI` conta como temporário, como na referência (F03).
fn not_found(failure: &Failure) -> bool {
    failure.status == Some(404)
}
