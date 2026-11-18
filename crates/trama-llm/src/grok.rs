//! O Grok por assinatura: o login com código de dispositivo (device flow OAuth, RFC 8628) e o
//! provider no proxy do Grok pela Responses (F17, F18).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use serde::Deserialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use trama_core::FailureCategory;

use crate::auth::Auth;
use crate::credentials::{CredentialError, Credentials, ProviderId};
use crate::login::oauth::{self, Answer};
use crate::login::session::Subscription;
use crate::login::{
    self, Availability, CLIENT_VERSION, DeviceCode, DevicePolling, Gate, LoginError, SignIn,
};
use crate::{EventStream, Failure, ModelsFuture, OpenAi, Provider, Request, RetryPolicy};

/// O emissor OAuth da xAI.
pub const DEFAULT_ISSUER: &str = "https://auth.x.ai";

/// O client id público que a referência usa no login do Grok. O Trama não tem app registrado na
/// xAI; o emissor pode recusá-lo (F20).
pub const DEFAULT_CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";

/// O proxy do Grok, onde os turnos vão pela Responses.
pub const DEFAULT_BASE_URL: &str = "https://cli-chat-proxy.grok.com/v1";

/// O que o login pede à conta.
const SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";

/// O `grant_type` do polling (RFC 8628, 3.4).
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

const PROVIDER: ProviderId = ProviderId::Grok;

/// O login do Grok com código de dispositivo.
///
/// O Trama pede um código ao emissor, quem chama mostra o código e a página para a pessoa
/// autorizar, e o Trama consulta o emissor até a autorização sair. O refresh token e o access
/// token ficam nas credenciais cifradas.
///
/// Os clones dividem a disponibilidade: um emissor que recusa o cliente desliga o login em todos.
#[derive(Clone)]
pub struct GrokLogin {
    credentials: Arc<Credentials>,
    issuer: String,
    client_id: String,
    polling: DevicePolling,
    client: reqwest::Client,
    gate: Gate,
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

/// A autorização de dispositivo que o emissor devolve.
#[derive(Deserialize)]
struct DeviceAuthorization {
    device_code: String,
    user_code: String,
    verification_uri: String,
    #[serde(default)]
    verification_uri_complete: Option<String>,
    expires_in: u64,
    #[serde(default)]
    interval: Option<u64>,
}

impl GrokLogin {
    /// O login no emissor da xAI, com o client id padrão, guardando os tokens em `credentials`.
    pub fn new(credentials: Arc<Credentials>) -> Self {
        GrokLogin {
            credentials,
            issuer: DEFAULT_ISSUER.to_owned(),
            client_id: DEFAULT_CLIENT_ID.to_owned(),
            polling: DevicePolling::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            gate: Gate::default(),
        }
    }

    /// Troca o emissor (`https://auth.x.ai`), para o servidor local dos testes.
    pub fn with_issuer(mut self, issuer: impl Into<String>) -> Self {
        self.issuer = issuer.into().trim_end_matches('/').to_owned();
        self
    }

    /// Troca o client id. O login volta a ficar disponível: a recusa era do outro cliente.
    pub fn with_client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = client_id.into();
        self.gate = Gate::default();
        self
    }

    /// Troca as esperas entre as consultas ao emissor.
    pub fn with_polling(mut self, polling: DevicePolling) -> Self {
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
        let device_url = format!("{}/oauth2/device/code", self.issuer);
        let fields = [("client_id", self.client_id.as_str()), ("scope", SCOPE)];
        let asking = oauth::post_form(&self.client, &device_url, &headers, &fields);
        let answer = tokio::select! {
            () = cancel.cancelled() => return Err(LoginError::Cancelled),
            answer = asking => answer.map_err(|error| login::network(PROVIDER, &error))?,
        };
        let authorization = match answer {
            Answer::Success(body) => device_authorization(&body)?,
            Answer::Error(error) => return login::rejection(PROVIDER, &self.gate, error),
            Answer::Other { status, body } => return Err(login::issuer(PROVIDER, status, body)),
        };
        let code = DeviceCode {
            verification_uri_complete: complete_uri(&authorization)?,
            user_code: authorization.user_code,
            verification_uri: authorization.verification_uri,
            expires_in: Duration::from_secs(authorization.expires_in),
        };
        let deadline = Instant::now() + code.expires_in;
        show_code(&code);

        let token_url = format!("{}/oauth2/token", self.issuer);
        let fields = [
            ("grant_type", DEVICE_GRANT),
            ("device_code", authorization.device_code.as_str()),
            ("client_id", self.client_id.as_str()),
        ];
        let mut interval = authorization
            .interval
            .map_or(self.polling.default_interval, Duration::from_secs)
            .max(self.polling.minimum_interval);
        let tokens = loop {
            tokio::select! {
                () = cancel.cancelled() => return Err(LoginError::Cancelled),
                () = tokio::time::sleep(interval) => {}
            }
            if Instant::now() >= deadline {
                return Err(LoginError::Expired { provider: PROVIDER });
            }
            let polling = oauth::post_form(&self.client, &token_url, &headers, &fields);
            let answer = tokio::select! {
                () = cancel.cancelled() => return Err(LoginError::Cancelled),
                answer = polling => answer.map_err(|error| login::network(PROVIDER, &error))?,
            };
            match answer {
                Answer::Success(body) => break login::tokens(PROVIDER, &body)?,
                Answer::Error(error) => match error.error.as_str() {
                    "authorization_pending" => {}
                    "slow_down" => interval += self.polling.slow_down_step,
                    "expired_token" => return Err(LoginError::Expired { provider: PROVIDER }),
                    _ => return login::rejection(PROVIDER, &self.gate, error),
                },
                Answer::Other { status, body } => {
                    return Err(login::issuer(PROVIDER, status, body));
                }
            }
        };
        let kept = login::kept(PROVIDER, &tokens, None, None)?;
        login::keep(&self.credentials, PROVIDER, kept).await?;
        Ok(SignIn::SignedIn { account_id: None })
    }

    /// Sai da conta: apaga os tokens guardados.
    pub fn sign_out(&self) -> Result<(), CredentialError> {
        self.credentials.remove(&PROVIDER)
    }

    /// O provider que responde com a assinatura deste login, renovando o access token neste
    /// emissor, com este client id.
    pub fn provider(&self) -> Grok {
        Grok::new(Subscription::new(
            PROVIDER,
            self.credentials.clone(),
            format!("{}/oauth2/token", self.issuer),
            self.client_id.clone(),
            identity(),
        ))
    }
}

/// O Grok por assinatura: a Responses no proxy do Grok, só por SSE.
///
/// Cada request leva o access token do login, renovado no emissor quando faltam menos de 300 s
/// para ele expirar, e os headers do proxy com a identidade do Trama (F20).
#[derive(Clone)]
pub struct Grok {
    responses: OpenAi,
}

impl fmt::Debug for Grok {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Grok")
            .field("responses", &self.responses)
            .finish()
    }
}

impl Grok {
    fn new(subscription: Subscription) -> Self {
        let mut responses = OpenAi::compatible(
            DEFAULT_BASE_URL.to_owned(),
            Auth::Subscription(Arc::new(subscription)),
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
            responses
                .add_header(name, value)
                .expect("os headers fixos do Grok são válidos");
        }
        Grok { responses }
    }

    /// Troca o endereço do proxy (`…/v1`), para o servidor local dos testes.
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.responses = self.responses.with_base_url(base_url);
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.responses = self.responses.with_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry.
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.responses = self.responses.with_retry(retry);
        self
    }
}

impl Provider for Grok {
    /// O catálogo da conta do Grok ainda não está no Trama: a listagem falha com o motivo.
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(async {
            Err(Failure::new(
                FailureCategory::Unknown,
                None,
                "o catálogo de modelos do Grok ainda não está disponível no Trama",
            ))
        })
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        self.responses.stream(request, cancel)
    }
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

/// A autorização de dispositivo de uma resposta de sucesso, com os campos que o login precisa.
fn device_authorization(body: &str) -> Result<DeviceAuthorization, LoginError> {
    let invalid = |message: String| LoginError::Issuer {
        provider: PROVIDER,
        status: None,
        message,
    };
    let authorization: DeviceAuthorization = serde_json::from_str(body)
        .map_err(|error| invalid(format!("autorização de dispositivo ilegível: {error}")))?;
    if authorization.device_code.is_empty()
        || authorization.user_code.is_empty()
        || authorization.verification_uri.is_empty()
    {
        return Err(invalid("autorização de dispositivo incompleta".to_owned()));
    }
    Ok(authorization)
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
