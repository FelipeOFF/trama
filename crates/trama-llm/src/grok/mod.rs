//! O Grok por assinatura: o login com código de dispositivo (device flow OAuth, RFC 8628) e o
//! provider no proxy do Grok pela Responses (F17, F18).
//!
//! Without a login on the subscription, the same source answers with the xAI API key
//! (`XAI_API_KEY`, F19) on the xAI public API, billed by use (L181). The login wins over the key.

pub(crate) mod models;

use std::fmt;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use trama_core::FailureCategory;

use crate::credentials::{Credential, CredentialError, Credentials, ProviderId, Resolved};
use crate::login::device::{DeviceAuthorization, Issuer, Step};
use crate::login::session::Subscription;
use crate::login::{
    self, Availability, CLIENT_VERSION, DeviceCode, DevicePolling, Gate, LoginError, SignIn,
};
use crate::request_credential::RequestCredential;
use crate::{EventStream, Failure, Model, ModelsFuture, OpenAi, Provider, Request, RetryPolicy};

/// O emissor OAuth da xAI.
pub const DEFAULT_ISSUER: &str = "https://auth.x.ai";

/// O client id público que a referência usa no login do Grok. O Trama não tem app registrado na
/// xAI; o emissor pode recusá-lo (F20).
pub const DEFAULT_CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";

/// O proxy do Grok, onde os turnos vão pela Responses.
pub const DEFAULT_BASE_URL: &str = "https://cli-chat-proxy.grok.com/v1";

/// The xAI public API, where the turns go by Responses with the xAI key (L181).
pub const DEFAULT_API_URL: &str = "https://api.x.ai/v1";

/// Quanto a listagem de modelos espera a resposta, como na referência.
const LISTING_TIMEOUT: Duration = Duration::from_secs(30);

/// O que o login pede à conta.
const SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";
const TOKEN_PATH: &str = "/oauth2/token";

const PROVIDER: ProviderId = ProviderId::Grok;

/// O login do Grok com código de dispositivo.
///
/// O Trama pede um código ao emissor, quem chama mostra o código e a página para a pessoa
/// autorizar, e o Trama consulta o emissor até a autorização sair. O refresh token e o access
/// token ficam nas credenciais cifradas.
///
/// Os clones dividem a disponibilidade, porque um emissor que recusa o cliente desliga o login em
/// todos, e a renovação do access token, que os providers do login fazem uma por vez.
#[derive(Clone)]
pub struct GrokLogin {
    credentials: Arc<Credentials>,
    issuer: String,
    client_id: String,
    polling: DevicePolling,
    client: crate::http::Client,
    gate: Gate,
    subscription: Arc<Subscription>,
}

impl fmt::Debug for GrokLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GrokLogin")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("polling", &self.polling)
            .field("availability", &self.gate.availability())
            .finish_non_exhaustive()
    }
}

impl GrokLogin {
    /// O login no emissor da xAI, com o client id padrão, guardando os tokens em `credentials`.
    pub fn new(credentials: Arc<Credentials>) -> Self {
        let issuer = DEFAULT_ISSUER.to_owned();
        let client_id = DEFAULT_CLIENT_ID.to_owned();
        Self {
            subscription: subscription(&credentials, &issuer, &client_id),
            credentials,
            issuer,
            client_id,
            polling: DevicePolling::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            gate: Gate::default(),
        }
    }

    /// Troca o emissor (`https://auth.x.ai`), para o servidor local dos testes.
    #[must_use]
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        issuer
            .into()
            .trim_end_matches('/')
            .clone_into(&mut self.issuer);
        self.subscription = subscription(&self.credentials, &self.issuer, &self.client_id);
        self
    }

    /// Troca o client id. O login volta a ficar disponível: a recusa era do outro cliente.
    #[must_use]
    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = client_id.into();
        self.gate = Gate::default();
        self.subscription = subscription(&self.credentials, &self.issuer, &self.client_id);
        self
    }

    /// Troca as esperas entre as consultas ao emissor.
    #[must_use]
    pub const fn with_polling(mut self, polling: DevicePolling) -> Self {
        self.polling = polling;
        self
    }

    /// Se o login está disponível, ou o motivo de não estar.
    pub fn availability(&self) -> Availability {
        self.gate.availability()
    }

    /// Entra com a conta do Grok.
    ///
    /// `show_code` recebe o código e a página onde a pessoa o confirma; o login consulta o emissor
    /// até a pessoa autorizar ou recusar, o código expirar ou `cancel` disparar.
    pub async fn sign_in(
        &self,
        show_code: impl FnOnce(&DeviceCode) + Send,
        cancel: CancellationToken,
    ) -> Result<SignIn, LoginError> {
        if let Some(reason) = self.gate.reason() {
            return Ok(SignIn::Unavailable { reason });
        }
        let headers = identity();
        let issuer = Issuer {
            provider: PROVIDER,
            client_id: &self.client_id,
            gate: &self.gate,
            client: &self.client,
            headers: &headers,
        };
        let device_url = format!("{}/oauth2/device/code", self.issuer);
        let authorization = match issuer.authorize(&device_url, SCOPE, &cancel).await? {
            Step::Done(authorization) => authorization,
            Step::Refused(refused) => return Ok(refused),
        };
        let code = DeviceCode {
            verification_uri_complete: complete_uri(&authorization)?,
            user_code: authorization.user_code.clone(),
            verification_uri: authorization.verification_uri.clone(),
            expires_in: Duration::from_secs(authorization.expires_in),
        };
        let deadline = Instant::now() + code.expires_in;
        show_code(&code);

        let token_url = format!("{}{TOKEN_PATH}", self.issuer);
        let tokens = match issuer
            .poll(&token_url, &authorization, self.polling, deadline, &cancel)
            .await?
        {
            Step::Done(tokens) => tokens,
            Step::Refused(refused) => return Ok(refused),
        };
        let kept = login::kept(PROVIDER, &tokens, None, None)?.with_issuer(self.issuer.as_str());
        login::keep(&self.credentials, PROVIDER, kept).await?;
        Ok(SignIn::SignedIn { account_id: None })
    }

    /// Sai da conta: apaga os tokens guardados. Sem login, não faz nada.
    pub async fn sign_out(&self) -> Result<(), LoginError> {
        login::forget(&self.credentials, PROVIDER).await
    }

    /// O provider que responde com a assinatura deste login, renovando o access token neste
    /// emissor, com este client id. Os providers do mesmo login renovam um de cada vez: o segundo
    /// usa o token que o primeiro renovou.
    pub fn provider(&self) -> Grok {
        Grok::new(self.subscription.clone(), Arc::clone(&self.credentials))
    }
}

/// O Grok por assinatura: a Responses no proxy do Grok, só por SSE.
///
/// Cada request leva o access token do login, renovado no emissor quando faltam menos de 300 s
/// para ele expirar, e os headers do proxy com a identidade do Trama (F20). Without a login, with
/// the xAI key, each request goes to the xAI public API instead (L181).
#[derive(Clone)]
pub struct Grok {
    responses: OpenAi,
    /// The xAI public API, with the key of [`ProviderId::XAi`].
    api: OpenAi,
    credentials: Arc<Credentials>,
}

impl fmt::Debug for Grok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grok")
            .field("responses", &self.responses)
            .field("api", &self.api)
            .finish_non_exhaustive()
    }
}

/// How a request of the Grok source is answered.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// With the login on the subscription, on the Grok proxy.
    Subscription,
    /// With the xAI key, on the xAI public API.
    ApiKey,
}

impl Grok {
    fn new(subscription: Arc<Subscription>, credentials: Arc<Credentials>) -> Self {
        let mut responses = OpenAi::compatible(
            DEFAULT_BASE_URL.to_owned(),
            RequestCredential::Subscription(subscription),
        );
        // `x-xai-token-auth` diz de que cliente é o token, o do client id público; o resto é a
        // identidade do Trama.
        for (name, value) in [
            ("x-xai-token-auth", "xai-grok-cli"),
            ("x-grok-client-mode", "ui"),
            ("x-grok-client-version", CLIENT_VERSION),
            ("x-grok-client-identifier", "trama"),
            ("user-agent", login::USER_AGENT),
        ] {
            responses.add_static_header(name, value);
        }
        let api = OpenAi::compatible(
            DEFAULT_API_URL.to_owned(),
            RequestCredential::Credentials(Arc::clone(&credentials), ProviderId::XAi),
        );
        Self {
            responses,
            api,
            credentials,
        }
    }

    /// Troca o endereço do proxy (`…/v1`), para o servidor local dos testes.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.responses = self.responses.with_base_url(base_url);
        self
    }

    /// Changes the address of the xAI public API (`…/v1`) the key goes to.
    #[must_use]
    pub fn with_api_url(mut self, api_url: impl Into<String>) -> Self {
        self.api = self.api.with_base_url(api_url);
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.responses = self.responses.with_connect_timeout(connect_timeout);
        self.api = self.api.with_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.responses = self.responses.with_retry(retry);
        self.api = self.api.with_retry(retry);
        self
    }

    /// The subscription when there is a login, else the xAI key when there is one, else the
    /// subscription, which asks for the login. The credentials are read outside the runtime: the
    /// keychain may wait for the person.
    async fn access(&self) -> Result<Access, Failure> {
        let credentials = Arc::clone(&self.credentials);
        tokio::task::spawn_blocking(move || {
            if matches!(credentials.get(&PROVIDER)?, Some(Credential::OAuth(_))) {
                return Ok(Access::Subscription);
            }
            Ok(match credentials.resolve(&ProviderId::XAi)? {
                Some(Resolved {
                    credential: Credential::ApiKey { .. },
                    ..
                }) => Access::ApiKey,
                _ => Access::Subscription,
            })
        })
        .await
        .map_err(|_| {
            Failure::new(
                FailureCategory::Internal,
                None,
                "a leitura do login do Grok parou",
            )
        })?
        .map_err(|error: CredentialError| {
            Failure::new(
                FailureCategory::Authentication,
                None,
                format!("não foi possível ler as credenciais do Grok: {error}"),
            )
        })
    }

    /// Os modelos da listagem do proxy que o Trama usa (F24). Sem nenhum, a conta não tem acesso
    /// a um modelo do Trama, e a listagem falha.
    async fn list_models(&self) -> Result<Vec<Model>, Failure> {
        let models = listed(async {
            match self.access().await? {
                Access::Subscription => self
                    .responses
                    .get::<models::Listing>("/models", "Grok")
                    .await
                    .map(|listing| listing.models()),
                Access::ApiKey => self
                    .api
                    .get::<models::ApiListing>("/models", "xAI")
                    .await
                    .map(|listing| listing.models()),
            }
        })
        .await?;
        if models.is_empty() {
            return Err(Failure::new(
                FailureCategory::PermissionDenied,
                None,
                "a conta do Grok não tem nenhum modelo que o Trama sabe usar",
            ));
        }
        Ok(models)
    }
}

/// The listing within the time the reference waits for it.
async fn listed<T>(listing: impl Future<Output = Result<T, Failure>>) -> Result<T, Failure> {
    tokio::time::timeout(LISTING_TIMEOUT, listing)
        .await
        .map_err(|_| {
            Failure::new(
                FailureCategory::Timeout,
                None,
                format!(
                    "a listagem de modelos do Grok não respondeu em {} s",
                    LISTING_TIMEOUT.as_secs()
                ),
            )
        })?
}

impl Provider for Grok {
    /// Os modelos da listagem do proxy, como na referência: só os que ela aceita, com a janela
    /// de contexto e os níveis de esforço da listagem.
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(self.list_models())
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        let grok = self.clone();
        crate::stream::forward_billed(cancel.clone(), async move {
            let (provider, metered) = match grok.access().await? {
                Access::Subscription => (grok.responses, false),
                Access::ApiKey => (grok.api, true),
            };
            Ok((provider.stream(request, cancel), metered))
        })
    }
}

/// O login guardado, renovado em `issuer` com `client_id`.
fn subscription(
    credentials: &Arc<Credentials>,
    issuer: &str,
    client_id: &str,
) -> Arc<Subscription> {
    Arc::new(Subscription::new(
        PROVIDER,
        credentials.clone(),
        issuer.to_owned(),
        TOKEN_PATH,
        client_id.to_owned(),
        identity(),
    ))
}

/// Os headers com a identidade do Trama nos pedidos ao emissor (F20).
fn identity() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(login::USER_AGENT));
    headers.insert(
        "x-grok-client-version",
        HeaderValue::from_static(CLIENT_VERSION),
    );
    headers.insert("x-grok-client-surface", HeaderValue::from_static("ui"));
    headers
}

/// A página com o código preenchido: a do emissor, senão a de verificação com o `user_code`.
fn complete_uri(authorization: &DeviceAuthorization) -> Result<String, LoginError> {
    if let Some(complete) = &authorization.verification_uri_complete {
        return Ok(complete.clone());
    }
    let mut url =
        url::Url::parse(&authorization.verification_uri).map_err(|error| LoginError::Issuer {
            provider: PROVIDER,
            status: None,
            message: format!("página de verificação inválida: {error}"),
        })?;
    url.query_pairs_mut()
        .append_pair("user_code", &authorization.user_code);
    Ok(url.into())
}
