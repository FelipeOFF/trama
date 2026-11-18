//! O OpenCode Zen e o Go (F17): cada modelo vai pela API que o catálogo de metadados diz, com a
//! chave em `Authorization: Bearer`.
//!
//! A chave vale para o provider depois de conferida no endpoint de uso, como na referência. Uma
//! chave recusada deixa o provider indisponível: a listagem e os requests terminam com o motivo.

mod catalog;

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde::Deserialize;
use tokio_util::sync::CancellationToken;
use trama_core::FailureCategory;

use crate::auth::Auth;
use crate::chat::{ChatCompletions, Listing};
use crate::credentials::{Credentials, ProviderId};
use crate::openai::failure;
use crate::{
    Anthropic, Api, EventStream, Failure, Gemini, Model, ModelsFuture, OpenAi, Provider, Request,
    RetryPolicy, stream,
};

/// O endereço base do OpenCode Zen, sem a versão.
pub const ZEN_BASE_URL: &str = "https://opencode.ai/zen";

/// O endereço base do OpenCode Go, sem a versão.
pub const GO_BASE_URL: &str = "https://opencode.ai/zen/go";

/// O endpoint de uso da assinatura Go, onde a chave é conferida.
pub const USAGE_URL: &str = "https://opencode.ai/zen/go/v1/usage";

/// O catálogo de metadados dos modelos, que diz a API de cada um.
pub const CATALOG_URL: &str = "https://models.opencode.ai/api.json";

/// O header que leva a thread do request, como na referência.
const SESSION_HEADER: &str = "x-opencode-session";

/// O status do endpoint de uso para a chave recusada.
const UNAUTHORIZED: u16 = 401;

/// O status do endpoint de uso para a conta sem a assinatura Go.
const FORBIDDEN: u16 = 403;

/// Qual dos dois serviços do OpenCode.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Subscription {
    /// O Zen, cobrado por uso.
    Zen,
    /// O Go, a assinatura.
    Go,
}

impl Subscription {
    fn provider_id(self) -> ProviderId {
        match self {
            Subscription::Zen => ProviderId::OpenCodeZen,
            Subscription::Go => ProviderId::OpenCodeGo,
        }
    }

    const fn base_url(self) -> &'static str {
        match self {
            Subscription::Zen => ZEN_BASE_URL,
            Subscription::Go => GO_BASE_URL,
        }
    }

    /// O provider do serviço no catálogo de metadados.
    const fn catalog_key(self) -> &'static str {
        match self {
            Subscription::Zen => "opencode",
            Subscription::Go => "opencode-go",
        }
    }
}

impl fmt::Display for Subscription {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.provider_id().fmt(f)
    }
}

/// O OpenCode Zen ou o Go, com uma chave de API.
#[derive(Clone)]
pub struct OpenCode {
    subscription: Subscription,
    auth: Auth,
    base_url: String,
    usage_url: String,
    catalog_url: String,
    client: reqwest::Client,
    adapters: Adapters,
    state: Arc<Mutex<State>>,
}

/// O adapter de cada API, todos no endereço do serviço.
#[derive(Clone)]
struct Adapters {
    chat: ChatCompletions,
    responses: OpenAi,
    messages: Anthropic,
    gemini: Gemini,
}

/// O que o provider já sabe, dividido entre os clones.
#[derive(Default)]
struct State {
    /// A última chave conferida e o resultado, quando ele não muda com uma nova consulta: a
    /// chave aceita ou recusada. Outra chave é conferida de novo.
    checked: Option<(String, Result<(), Failure>)>,
    /// A API de cada modelo, da última leitura do catálogo.
    apis: HashMap<String, Api>,
}

impl OpenCode {
    /// O OpenCode Zen no endereço padrão, com `api_key`.
    pub fn zen(api_key: impl Into<String>) -> Self {
        OpenCode::new(Subscription::Zen, Auth::Key(api_key.into()))
    }

    /// O OpenCode Go no endereço padrão, com `api_key`.
    pub fn go(api_key: impl Into<String>) -> Self {
        OpenCode::new(Subscription::Go, Auth::Key(api_key.into()))
    }

    /// O serviço no endereço padrão, com a chave resolvida nas credenciais a cada request: a
    /// variável de ambiente, a chave guardada e, por fim, a que o CLI do OpenCode guardou no
    /// `auth.json` dele.
    pub fn from_credentials(subscription: Subscription, credentials: Arc<Credentials>) -> Self {
        let auth = Auth::Credentials(credentials, subscription.provider_id());
        OpenCode::new(subscription, auth)
    }

    fn new(subscription: Subscription, auth: Auth) -> Self {
        let base_url = subscription.base_url().to_owned();
        OpenCode {
            subscription,
            adapters: Adapters::new(subscription, &base_url, &auth),
            auth,
            base_url,
            usage_url: USAGE_URL.to_owned(),
            catalog_url: CATALOG_URL.to_owned(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            state: Arc::default(),
        }
    }

    /// Troca o endereço base, sem a versão (`…/zen`), para um proxy ou o servidor local dos
    /// testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.base_url = base_url.into();
        self.adapters.set_base_url(&self.base_url);
        self
    }

    /// Troca o endpoint de uso onde a chave é conferida.
    pub fn with_usage_url(mut self, url: impl Into<String>) -> Self {
        self.usage_url = url.into();
        self
    }

    /// Troca o endereço do catálogo de metadados.
    pub fn with_catalog_url(mut self, url: impl Into<String>) -> Self {
        self.catalog_url = url.into();
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.client = crate::http::client(connect_timeout);
        self.adapters.set_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry dos requests de modelo.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.adapters.set_retry(retry);
        self
    }

    /// Confere a chave no endpoint de uso, como na referência: o 401 recusa a chave, e o 403 diz
    /// que a conta não tem a assinatura Go, o que só impede o Go.
    ///
    /// A chave aceita ou recusada não é conferida de novo: a recusada deixa o provider
    /// indisponível, com o motivo, até a chave mudar. A conferência que falha no caminho (rede,
    /// erro do servidor) é feita de novo na próxima vez.
    pub async fn check_key(&self) -> Result<(), Failure> {
        let api_key = self.auth.key().await?.unwrap_or_default();
        if let Some(result) = self.checked(&api_key) {
            return result;
        }
        let result = self.ask_usage(&api_key).await;
        let settled = match &result {
            Ok(()) => true,
            Err(failure) => matches!(failure.status, Some(UNAUTHORIZED | FORBIDDEN)),
        };
        if settled {
            self.state().checked = Some((api_key, result.clone()));
        }
        result
    }

    /// O resultado guardado da conferência desta chave.
    fn checked(&self, api_key: &str) -> Option<Result<(), Failure>> {
        match &self.state().checked {
            Some((checked, result)) if checked == api_key => Some(result.clone()),
            _ => None,
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// O endpoint de uso sobre a chave.
    async fn ask_usage(&self, api_key: &str) -> Result<(), Failure> {
        let response = self
            .client
            .get(&self.usage_url)
            .header("accept", "application/json")
            .bearer_auth(api_key.trim())
            .send()
            .await
            .map_err(|error| stream::network(&error))?;
        let status = response.status().as_u16();
        match (status, self.subscription) {
            (200..=299, _) | (FORBIDDEN, Subscription::Zen) => Ok(()),
            (UNAUTHORIZED, _) => Err(Failure::new(
                FailureCategory::Authentication,
                Some(status),
                format!("o OpenCode recusou a chave de API do {}", self.subscription),
            )),
            (FORBIDDEN, Subscription::Go) => Err(Failure::new(
                FailureCategory::PermissionDenied,
                Some(status),
                "a conta do OpenCode não tem a assinatura Go",
            )),
            _ => Err(failure::error_response(response).await),
        }
    }

    /// Os modelos listados no serviço, com o que o catálogo de metadados diz de cada um.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        self.check_key().await?;
        let listing: Listing<Available> = self.adapters.chat.get("/models").await?;
        let ids: Vec<String> = listing.data.into_iter().map(|model| model.id).collect();
        let body = self.catalog().await?;
        let models = catalog::models(&body, self.subscription, &ids)?;
        self.state().apis = models
            .iter()
            .filter_map(|model| Some((model.id.clone(), model.api?)))
            .collect();
        Ok(models)
    }

    /// O corpo do catálogo de metadados.
    async fn catalog(&self) -> Result<String, Failure> {
        let response = self
            .client
            .get(&self.catalog_url)
            .header("accept", "application/json")
            .send()
            .await
            .map_err(|error| stream::network(&error))?;
        if !response.status().is_success() {
            return Err(failure::error_response(response).await);
        }
        response
            .text()
            .await
            .map_err(|error| stream::network(&error))
    }

    /// A API do modelo, depois de conferir a chave; sem ela guardada, lê o catálogo de novo.
    async fn api_of(&self, model: &str) -> Result<Api, Failure> {
        if let Some(api) = self.known_api(model) {
            self.check_key().await?;
            return Ok(api);
        }
        // A listagem confere a chave antes.
        self.list_models().await?;
        self.known_api(model).ok_or_else(|| {
            Failure::new(
                FailureCategory::NotFound,
                None,
                format!(
                    "o modelo `{model}` não está no catálogo do {}",
                    self.subscription
                ),
            )
        })
    }

    fn known_api(&self, model: &str) -> Option<Api> {
        self.state().apis.get(model).copied()
    }
}

/// Um modelo da listagem do serviço.
#[derive(Debug, Deserialize)]
struct Available {
    id: String,
}

impl Adapters {
    fn new(subscription: Subscription, base_url: &str, auth: &Auth) -> Self {
        let versioned = format!("{}/v1", base_url.trim_end_matches('/'));
        let mut adapters = Adapters {
            chat: ChatCompletions::new(subscription.to_string(), versioned.clone(), auth.clone()),
            responses: OpenAi::compatible(versioned, auth.clone()),
            messages: Anthropic::with_auth(auth.clone())
                .with_base_url(base_url)
                .with_bearer(),
            gemini: Gemini::compatible(base_url.to_owned(), "/v1", auth.clone()),
        };
        adapters.add_session_header();
        adapters
    }

    fn add_session_header(&mut self) {
        let thread = crate::headers::THREAD_ID;
        let valid = "o header da sessão é válido";
        self.chat.add_header(SESSION_HEADER, thread).expect(valid);
        self.responses
            .add_header(SESSION_HEADER, thread)
            .expect(valid);
        self.messages
            .add_header(SESSION_HEADER, thread)
            .expect(valid);
        self.gemini.add_header(SESSION_HEADER, thread).expect(valid);
    }

    fn set_base_url(&mut self, base_url: &str) {
        let versioned = format!("{}/v1", base_url.trim_end_matches('/'));
        self.chat.set_base_url(versioned.clone());
        self.responses = self.responses.clone().with_base_url(versioned);
        self.messages = self.messages.clone().with_base_url(base_url);
        self.gemini = self.gemini.clone().with_base_url(base_url);
    }

    fn set_connect_timeout(&mut self, connect_timeout: Duration) {
        self.chat.set_connect_timeout(connect_timeout);
        self.responses = self.responses.clone().with_connect_timeout(connect_timeout);
        self.messages = self.messages.clone().with_connect_timeout(connect_timeout);
        self.gemini = self.gemini.clone().with_connect_timeout(connect_timeout);
    }

    fn set_retry(&mut self, retry: RetryPolicy) {
        self.chat.set_retry(retry);
        self.responses = self.responses.clone().with_retry(retry);
        self.messages = self.messages.clone().with_retry(retry);
        self.gemini = self.gemini.clone().with_retry(retry);
    }

    fn stream(&self, api: Api, request: Request, cancel: CancellationToken) -> EventStream {
        match api {
            Api::ChatCompletions => self.chat.stream(request, cancel),
            Api::Responses => self.responses.stream(request, cancel),
            Api::Messages => self.messages.stream(request, cancel),
            Api::Gemini => self.gemini.stream(request, cancel),
        }
    }
}

impl fmt::Debug for OpenCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // A chave fica fora do Debug para não vazar em log.
        f.debug_struct("OpenCode")
            .field("subscription", &self.subscription)
            .field("base_url", &self.base_url)
            .finish_non_exhaustive()
    }
}

impl Provider for OpenCode {
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let provider = self.clone();
        stream::forward(cancel.clone(), async move {
            let api = provider.api_of(&request.model).await?;
            Ok(provider.adapters.stream(api, request, cancel))
        })
    }
}
