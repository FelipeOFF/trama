//! O login do GitHub Copilot pelo device flow do GitHub ou do GitHub Enterprise (F18).
//!
//! O refresh token fica nas credenciais cifradas, e o Trama renova o token direto no GitHub: é a
//! divergência obrigatória da referência, que renova num servidor dela.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use trama_core::{Clock, FailureCategory, SystemClock, Timestamp};

use super::{DEFAULT_API_URL, GitHub, USER_AGENT};
use crate::Failure;
use crate::credentials::{
    Credential, CredentialError, Credentials, OAuthTokens, ProviderId, Resolved,
};
use crate::stream;

/// O app do GitHub com que o Trama entra, o mesmo da referência.
pub const CLIENT_ID: &str = "6e3a0413e62d19d75ff1";

/// O que o login pede: ler o perfil e um refresh token para renovar sem a pessoa.
const SCOPE: &str = "read:user offline_access";

/// O `grant_type` do polling do device flow.
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Onde o GitHub entrega e renova os tokens.
const TOKEN_PATH: &str = "/login/oauth/access_token";

/// Quanto antes de expirar o access token é renovado (F18).
const RENEW_BEFORE: Duration = Duration::from_secs(300);

/// Quanto o polling desacelera a cada `slow_down`, como no RFC 8628 e na referência.
const SLOW_DOWN: Duration = Duration::from_secs(5);

/// O menor intervalo do polling, mesmo que o GitHub peça menos.
const MIN_INTERVAL: Duration = Duration::from_secs(1);

/// O maior prazo do código de dispositivo, mesmo que o GitHub dê mais.
const MAX_CODE_LIFETIME: Duration = Duration::from_secs(900);

/// A consulta que descobre o endpoint da API do Copilot da conta.
const ENDPOINT_QUERY: &str = "query { viewer { copilotEndpoints { api } } }";

/// O código que a pessoa digita no GitHub para autorizar o Trama.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    /// O código para digitar.
    pub user_code: String,
    /// A página do GitHub onde o código é digitado.
    pub verification_uri: String,
    /// Quanto tempo o código vale.
    pub expires_in: Duration,
}

/// Por que o login não terminou.
#[derive(Debug, thiserror::Error)]
pub enum LoginError {
    /// Quem chamou cancelou o login.
    #[error("o login do GitHub Copilot foi cancelado")]
    Cancelled,
    /// A pessoa recusou o acesso do Trama no GitHub.
    #[error("o acesso do Trama ao GitHub foi recusado")]
    Denied,
    /// O código de dispositivo expirou antes da autorização.
    #[error("o código do GitHub expirou antes da autorização; entre de novo")]
    Expired,
    /// O GitHub recusou o cliente do Trama, com o motivo (F20).
    #[error("o login do GitHub Copilot está indisponível: {0}")]
    Unavailable(String),
    /// O GitHub entregou o token sem o refresh token, que o Trama exige para renovar (F18).
    #[error("o GitHub não devolveu um refresh token; o login não foi guardado")]
    NoRefreshToken,
    /// As credenciais não puderam guardar o login.
    #[error("não foi possível guardar o login do GitHub Copilot: {0}")]
    Credentials(#[from] CredentialError),
    /// A conversa com o GitHub falhou.
    #[error("o login do GitHub Copilot falhou: {}", .0.message)]
    Failed(Failure),
}

/// O token e o endpoint com que um request fala com o Copilot.
#[derive(Debug, Clone)]
pub(super) struct Session {
    pub(super) token: String,
    pub(super) api_url: String,
    /// Quando o token expira; `None` num token que não expira, como o do ambiente.
    expires_at: Option<Timestamp>,
}

impl LoginError {
    /// A falha de um request que precisava do login.
    fn into_failure(self) -> Failure {
        match self {
            LoginError::Failed(failure) => failure,
            other => Failure::new(FailureCategory::Authentication, None, other.to_string()),
        }
    }
}

/// O login do GitHub Copilot, guardado nas credenciais.
///
/// Os clones dividem o token em cache: o provider feito com um login vê o `sign_out` dele.
#[derive(Clone)]
pub struct Login {
    credentials: Arc<Credentials>,
    github: GitHub,
    client: reqwest::Client,
    /// A sessão em uso, até 300 s antes de o token expirar. O lock também faz uma renovação por
    /// vez: o GitHub troca o refresh token a cada renovação, e duas ao mesmo tempo gastariam o
    /// mesmo.
    session: Arc<Mutex<Option<Session>>>,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("github", &self.github)
            .finish_non_exhaustive()
    }
}

impl Login {
    /// O login no github.com, guardado em `credentials`.
    pub fn new(credentials: Arc<Credentials>) -> Self {
        Login {
            credentials,
            github: GitHub::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            session: Arc::default(),
        }
    }

    /// Entra em outro GitHub, como um GitHub Enterprise.
    pub fn with_github(mut self, github: GitHub) -> Self {
        self.github = github;
        self
    }

    /// Entra pelo device flow: pede o código, entrega a `show_code` para a pessoa digitar no
    /// GitHub, espera a autorização e guarda os tokens e o endpoint da API.
    pub async fn sign_in(
        &self,
        show_code: impl FnOnce(&DeviceCode) + Send,
        cancel: CancellationToken,
    ) -> Result<(), LoginError> {
        tokio::select! {
            biased;
            () = cancel.cancelled() => Err(LoginError::Cancelled),
            result = self.device_flow(show_code) => result,
        }
    }

    /// O token e o endpoint do próximo request: o token de `GH_COPILOT_TOKEN` ou
    /// `GITHUB_COPILOT_TOKEN`, com o endpoint da conta dele, senão o do login guardado.
    pub(super) async fn session(&self) -> Result<Session, Failure> {
        let mut cached = self.session.lock().await;
        if let Some(session) = cached.as_ref().filter(|session| fresh(session.expires_at)) {
            return Ok(session.clone());
        }
        let session = self.resolve().await?;
        *cached = Some(session.clone());
        Ok(session)
    }

    /// A sessão das credenciais, renovando o token do login quando ele está para expirar.
    async fn resolve(&self) -> Result<Session, Failure> {
        let credentials = self.credentials.clone();
        let resolved =
            tokio::task::spawn_blocking(move || credentials.resolve(&ProviderId::Copilot))
                .await
                .map_err(|error| stopped(&error))?;
        match resolved {
            Ok(Some(Resolved {
                credential: Credential::ApiKey { key },
                ..
            })) => {
                let api_url = self
                    .endpoint(&key)
                    .await
                    .map_err(LoginError::into_failure)?;
                Ok(Session {
                    token: key,
                    api_url,
                    expires_at: None,
                })
            }
            Ok(Some(Resolved {
                credential: Credential::OAuth(tokens),
                ..
            })) => {
                let tokens = match tokens.access_token.as_deref() {
                    Some(_) if fresh(tokens.expires_at) => tokens,
                    _ => self.renew(tokens).await?,
                };
                Ok(Session {
                    token: tokens.access_token.unwrap_or_default(),
                    api_url: tokens.api_url.unwrap_or_else(|| DEFAULT_API_URL.to_owned()),
                    expires_at: tokens.expires_at,
                })
            }
            _ => Err(Failure::new(
                FailureCategory::Authentication,
                None,
                "nenhum login do GitHub Copilot: entre com o código do GitHub ou defina \
                 GH_COPILOT_TOKEN"
                    .to_owned(),
            )),
        }
    }

    /// Renova o access token com o refresh token, direto no GitHub onde a pessoa entrou, e
    /// guarda os tokens novos.
    async fn renew(&self, tokens: OAuthTokens) -> Result<OAuthTokens, Failure> {
        let issuer = tokens
            .issuer_url
            .clone()
            .unwrap_or_else(|| self.github.web_url().to_owned());
        let http = self
            .client
            .post(format!("{issuer}{TOKEN_PATH}"))
            .header("accept", "application/json")
            .header("user-agent", USER_AGENT)
            .form(&[
                ("client_id", CLIENT_ID),
                ("grant_type", "refresh_token"),
                ("refresh_token", &tokens.refresh_token),
            ]);
        let granted = match read::<Answer<Granted>>(http)
            .await
            .map_err(LoginError::into_failure)?
        {
            Answer::Done(granted) => granted,
            Answer::Error(error) => {
                return Err(Failure::new(
                    FailureCategory::Authentication,
                    None,
                    format!(
                        "o GitHub recusou renovar o login do GitHub Copilot ({}): entre de novo",
                        error.reason()
                    ),
                ));
            }
        };
        let mut renewed = tokens;
        if let Some(refresh_token) = granted.refresh_token.filter(|token| !token.is_empty()) {
            renewed.refresh_token = refresh_token;
        }
        renewed.access_token = Some(granted.access_token);
        renewed.expires_at = expiry(granted.expires_in);
        let credentials = self.credentials.clone();
        let stored = renewed.clone();
        tokio::task::spawn_blocking(move || {
            credentials.set(&ProviderId::Copilot, Credential::OAuth(stored))
        })
        .await
        .map_err(|error| stopped(&error))?
        .map_err(|error| {
            Failure::new(
                FailureCategory::Authentication,
                None,
                format!("não foi possível guardar o token renovado do GitHub Copilot: {error}"),
            )
        })?;
        Ok(renewed)
    }

    /// Sai: apaga o login guardado. Sem login, não faz nada.
    pub async fn sign_out(&self) -> Result<(), LoginError> {
        let mut cached = self.session.lock().await;
        let credentials = self.credentials.clone();
        tokio::task::spawn_blocking(move || credentials.remove(&ProviderId::Copilot))
            .await
            .map_err(|error| LoginError::Failed(stopped(&error)))??;
        *cached = None;
        Ok(())
    }

    async fn device_flow(
        &self,
        show_code: impl FnOnce(&DeviceCode) + Send,
    ) -> Result<(), LoginError> {
        let started = match self
            .form::<Started>(
                "/login/device/code",
                &[("client_id", CLIENT_ID), ("scope", SCOPE)],
            )
            .await?
        {
            Answer::Done(started) => started,
            Answer::Error(error) => return Err(LoginError::Unavailable(error.reason())),
        };
        // A página que a pessoa abre precisa ser a do GitHub onde ela entra, como na referência:
        // um endereço de fora seria um convite para digitar o código num site falso.
        let expected = self.github.web("/login/device");
        if started.verification_uri != expected {
            return Err(LoginError::Unavailable(format!(
                "o GitHub mandou uma página de verificação inesperada: {}",
                started.verification_uri
            )));
        }
        let expires_in = Duration::from_secs(started.expires_in).min(MAX_CODE_LIFETIME);
        let deadline = tokio::time::Instant::now() + expires_in;
        show_code(&DeviceCode {
            user_code: started.user_code,
            verification_uri: started.verification_uri,
            expires_in,
        });
        let mut interval = Duration::from_secs(started.interval).max(MIN_INTERVAL);
        let granted = loop {
            tokio::time::sleep(interval).await;
            if tokio::time::Instant::now() >= deadline {
                return Err(LoginError::Expired);
            }
            let polled = self
                .form::<Granted>(
                    TOKEN_PATH,
                    &[
                        ("client_id", CLIENT_ID),
                        ("device_code", &started.device_code),
                        ("grant_type", DEVICE_GRANT),
                    ],
                )
                .await?;
            let error = match polled {
                Answer::Done(granted) => break granted,
                Answer::Error(error) => error,
            };
            match error.error.as_str() {
                "authorization_pending" => {}
                "slow_down" => interval += SLOW_DOWN,
                "expired_token" => return Err(LoginError::Expired),
                "access_denied" => return Err(LoginError::Denied),
                _ => return Err(LoginError::Unavailable(error.reason())),
            }
        };
        let refresh_token = granted
            .refresh_token
            .filter(|token| !token.is_empty())
            .ok_or(LoginError::NoRefreshToken)?;
        let api_url = self.endpoint(&granted.access_token).await?;
        let tokens = OAuthTokens::new(refresh_token)
            .with_access(granted.access_token, expiry(granted.expires_in))
            .with_issuer(self.github.web_url())
            .with_api(api_url);
        let mut cached = self.session.lock().await;
        let credentials = self.credentials.clone();
        tokio::task::spawn_blocking(move || {
            credentials.set(&ProviderId::Copilot, Credential::OAuth(tokens))
        })
        .await
        .map_err(|error| LoginError::Failed(stopped(&error)))??;
        // O próximo request usa a conta nova.
        *cached = None;
        Ok(())
    }

    /// O endpoint da API do Copilot da conta, pelo GraphQL do GitHub. Uma resposta sem o endpoint,
    /// mesmo com status de erro, cai no endpoint padrão, como na referência; só a falha de rede
    /// sobe.
    async fn endpoint(&self, access_token: &str) -> Result<String, LoginError> {
        let http = self
            .client
            .post(self.github.graphql_url())
            .header("accept", "application/json")
            .header("user-agent", USER_AGENT)
            .header("content-type", "application/json")
            .bearer_auth(access_token)
            .body(json!({ "query": ENDPOINT_QUERY }).to_string());
        let answer = match read::<Graphql>(http).await {
            Ok(answer) => answer,
            Err(LoginError::Failed(failure)) if failure.status.is_none() => {
                return Err(LoginError::Failed(failure));
            }
            Err(_) => Graphql { data: None },
        };
        Ok(answer
            .data
            .and_then(|data| data.viewer)
            .and_then(|viewer| viewer.copilot_endpoints)
            .and_then(|endpoints| endpoints.api)
            .unwrap_or_else(|| DEFAULT_API_URL.to_owned()))
    }

    /// Um POST de formulário ao site do GitHub, com a resposta em JSON.
    async fn form<T: for<'de> Deserialize<'de>>(
        &self,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<Answer<T>, LoginError> {
        let http = self
            .client
            .post(self.github.web(path))
            .header("accept", "application/json")
            .header("user-agent", USER_AGENT)
            .form(fields);
        read(http).await
    }
}

/// Lê a resposta JSON de um request ao GitHub. Um status de erro sem o JSON esperado deixa o
/// login indisponível, com o status e o corpo como motivo.
async fn read<T: for<'de> Deserialize<'de>>(
    http: reqwest::RequestBuilder,
) -> Result<T, LoginError> {
    let response = http
        .send()
        .await
        .map_err(|error| LoginError::Failed(stream::network(&error)))?;
    let status = response.status();
    let body = response
        .text()
        .await
        .map_err(|error| LoginError::Failed(stream::network(&error)))?;
    match serde_json::from_str(&body) {
        Ok(answer) => Ok(answer),
        Err(_) if !status.is_success() => Err(LoginError::Unavailable(format!(
            "o GitHub respondeu {}: {}",
            status.as_u16(),
            body.trim()
        ))),
        Err(error) => Err(LoginError::Failed(Failure::new(
            FailureCategory::Internal,
            Some(status.as_u16()),
            format!("resposta ilegível do GitHub: {error}"),
        ))),
    }
}

/// O instante em que um token que vale `expires_in` segundos expira; sem prazo, não expira.
fn expiry(expires_in: Option<u64>) -> Option<Timestamp> {
    let seconds = i64::try_from(expires_in?).ok()?;
    let now = SystemClock.now().as_millis();
    Some(Timestamp::from_millis(
        now.saturating_add(seconds.saturating_mul(1000)),
    ))
}

/// Se um access token que expira em `expires_at` ainda vale por mais de 300 s.
fn fresh(expires_at: Option<Timestamp>) -> bool {
    let Some(expires_at) = expires_at else {
        return true;
    };
    let margin = i64::try_from(RENEW_BEFORE.as_millis()).unwrap_or(i64::MAX);
    expires_at.as_millis() > SystemClock.now().as_millis().saturating_add(margin)
}

fn stopped(error: &tokio::task::JoinError) -> Failure {
    Failure::new(
        FailureCategory::Internal,
        None,
        format!("a gravação das credenciais parou: {error}"),
    )
}

/// A resposta do pedido de código de dispositivo.
#[derive(Debug, Deserialize)]
struct Started {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
}

/// O intervalo do polling quando o GitHub não diz, o do RFC 8628.
fn default_interval() -> u64 {
    5
}

/// Uma resposta do device flow: o que foi pedido, ou o erro OAuth, que o GitHub manda com 200.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Answer<T> {
    Error(OAuthError),
    Done(T),
}

/// Um erro OAuth do GitHub.
#[derive(Debug, Deserialize)]
struct OAuthError {
    error: String,
    #[serde(default)]
    error_description: Option<String>,
}

impl OAuthError {
    /// O motivo para a pessoa: a descrição do GitHub, senão o código do erro.
    fn reason(self) -> String {
        self.error_description
            .filter(|description| !description.is_empty())
            .unwrap_or(self.error)
    }
}

/// Os tokens que o GitHub entregou.
#[derive(Debug, Deserialize)]
struct Granted {
    access_token: String,
    #[serde(default)]
    expires_in: Option<u64>,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Graphql {
    #[serde(default)]
    data: Option<GraphqlData>,
}

#[derive(Debug, Deserialize)]
struct GraphqlData {
    #[serde(default)]
    viewer: Option<Viewer>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Viewer {
    #[serde(default)]
    copilot_endpoints: Option<Endpoints>,
}

#[derive(Debug, Deserialize)]
struct Endpoints {
    #[serde(default)]
    api: Option<String>,
}
