//! O login do GitHub Copilot pelo device flow do GitHub ou do GitHub Enterprise (F18).
//!
//! O refresh token fica nas credenciais cifradas, e o Trama renova o token direto no GitHub: é a
//! divergência obrigatória da referência, que renova num servidor dela.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{ACCEPT, HeaderMap, HeaderValue, USER_AGENT as USER_AGENT_HEADER};
use serde::Deserialize;
use serde_json::json;
use tokio::sync::Mutex;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;
use trama_core::{Clock, FailureCategory, SystemClock, Timestamp};

use super::{DEFAULT_API_URL, GitHub, USER_AGENT};
use crate::credentials::{Credential, Credentials, OAuthTokens, ProviderId, Resolved};
use crate::login::device::{Issuer, Step};
use crate::login::oauth::{self, Answer, TokenResponse};
use crate::login::{self, Availability, DeviceCode, DevicePolling, Gate, LoginError, SignIn};
use crate::{Failure, failure, stream};

/// O app do GitHub com que o Trama entra, o mesmo da referência.
pub const CLIENT_ID: &str = "6e3a0413e62d19d75ff1";

/// O que o login pede: ler o perfil e um refresh token para renovar sem a pessoa.
const SCOPE: &str = "read:user offline_access";

/// Onde o GitHub entrega e renova os tokens.
const TOKEN_PATH: &str = "/login/oauth/access_token";

/// Quanto antes de expirar o access token é renovado (F18).
const RENEW_BEFORE: Duration = Duration::from_secs(300);

/// O maior prazo do código de dispositivo, mesmo que o GitHub dê mais.
const MAX_CODE_LIFETIME: Duration = Duration::from_secs(900);

const PROVIDER: ProviderId = ProviderId::Copilot;

/// A consulta que descobre o endpoint da API do Copilot da conta.
const ENDPOINT_QUERY: &str = "query { viewer { copilotEndpoints { api } } }";

/// O token e o endpoint com que um request fala com o Copilot.
#[derive(Debug, Clone)]
pub(super) struct Session {
    pub(super) token: String,
    pub(super) api_url: String,
    /// Quando o token expira; `None` num token que não expira, como o do ambiente.
    expires_at: Option<Timestamp>,
}

/// O login do GitHub Copilot, guardado nas credenciais.
///
/// Os clones dividem o token em cache: o provider feito com um login vê o `sign_out` dele.
#[derive(Clone)]
pub struct Login {
    credentials: Arc<Credentials>,
    github: GitHub,
    polling: DevicePolling,
    client: reqwest::Client,
    /// Se o GitHub recusou o cliente do Trama, dividido entre os clones (F20).
    gate: Gate,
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
            polling: DevicePolling::default(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            gate: Gate::default(),
            session: Arc::default(),
        }
    }

    /// Entra em outro GitHub, como um GitHub Enterprise.
    pub fn with_github(mut self, github: GitHub) -> Self {
        self.github = github;
        self
    }

    /// Troca as esperas entre as consultas ao GitHub.
    pub fn with_polling(mut self, polling: DevicePolling) -> Self {
        self.polling = polling;
        self
    }

    /// Se o login está disponível, ou o motivo de não estar.
    pub fn availability(&self) -> Availability {
        self.gate.availability()
    }

    /// Entra pelo device flow: pede o código, entrega a `show_code` para a pessoa digitar no
    /// GitHub, espera a autorização e guarda os tokens e o endpoint da API.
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
            client_id: CLIENT_ID,
            gate: &self.gate,
            client: &self.client,
            headers: &headers,
        };
        let device_url = self.github.web("/login/device/code");
        let authorization = match issuer.authorize(&device_url, SCOPE, &cancel).await? {
            Step::Done(authorization) => authorization,
            Step::Refused(refused) => return Ok(refused),
        };
        // A página que a pessoa abre precisa ser a do GitHub onde ela entra, como na referência:
        // um endereço de fora seria um convite para digitar o código num site falso.
        let page = self.github.web("/login/device");
        if authorization.verification_uri != page {
            return Err(LoginError::Issuer {
                provider: PROVIDER,
                status: None,
                message: format!(
                    "o GitHub mandou uma página de verificação inesperada: {}",
                    authorization.verification_uri
                ),
            });
        }
        let expires_in = Duration::from_secs(authorization.expires_in).min(MAX_CODE_LIFETIME);
        let deadline = Instant::now() + expires_in;
        show_code(&DeviceCode {
            user_code: authorization.user_code.clone(),
            verification_uri: page.clone(),
            verification_uri_complete: page,
            expires_in,
        });
        let token_url = self.github.web(TOKEN_PATH);
        let tokens = match issuer
            .poll(&token_url, &authorization, self.polling, deadline, &cancel)
            .await?
        {
            Step::Done(tokens) => tokens,
            Step::Refused(refused) => return Ok(refused),
        };
        let kept = login::kept(PROVIDER, &tokens, None, None)?;
        let api_url = tokio::select! {
            () = cancel.cancelled() => return Err(LoginError::Cancelled),
            api_url = self.endpoint(&tokens.access_token) => api_url.map_err(|failure| {
                LoginError::Network { provider: PROVIDER, message: failure.message }
            })?,
        };
        let kept = kept.with_issuer(self.github.web_url()).with_api(api_url);
        let mut cached = self.session.lock().await;
        login::keep(&self.credentials, PROVIDER, kept).await?;
        // O próximo request usa a conta nova.
        *cached = None;
        Ok(SignIn::SignedIn { account_id: None })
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
                let api_url = self.endpoint(&key).await?;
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
    async fn renew(&self, previous: OAuthTokens) -> Result<OAuthTokens, Failure> {
        let issuer = previous
            .issuer_url
            .clone()
            .unwrap_or_else(|| self.github.web_url().to_owned());
        let fields = [
            ("client_id", CLIENT_ID),
            ("grant_type", "refresh_token"),
            ("refresh_token", previous.refresh_token.as_str()),
        ];
        let answer = oauth::post_form(
            &self.client,
            &format!("{issuer}{TOKEN_PATH}"),
            &identity(),
            &fields,
        )
        .await
        .map_err(|error| stream::network(&error))?;
        let tokens: TokenResponse = match answer {
            Answer::Success(body) => serde_json::from_str(&body).map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível do GitHub na renovação: {error}"),
                )
            })?,
            Answer::Error(error) => {
                return Err(Failure::new(
                    FailureCategory::Authentication,
                    Some(error.status),
                    format!(
                        "o GitHub recusou renovar o login do GitHub Copilot; entre de novo: {}",
                        error.reason()
                    ),
                ));
            }
            Answer::Other { status, body } => {
                return Err(Failure::new(
                    failure::from_http_status(status, &body),
                    Some(status),
                    format!("o GitHub não renovou o login do GitHub Copilot: {body}"),
                ));
            }
        };
        let renewed = login::kept(PROVIDER, &tokens, Some(&previous), None)
            .expect("com os tokens anteriores, sempre há refresh token");
        login::keep(&self.credentials, PROVIDER, renewed.clone())
            .await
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
        let removing = tokio::task::spawn_blocking(move || credentials.remove(&PROVIDER));
        match removing.await {
            Ok(removed) => removed?,
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
        *cached = None;
        Ok(())
    }

    /// O endpoint da API do Copilot da conta, pelo GraphQL do GitHub. Uma resposta sem o endpoint,
    /// mesmo com status de erro, cai no endpoint padrão, como na referência; só a falha de rede
    /// sobe.
    async fn endpoint(&self, access_token: &str) -> Result<String, Failure> {
        let response = self
            .client
            .post(self.github.graphql_url())
            .headers(identity())
            .header("content-type", "application/json")
            .bearer_auth(access_token)
            .body(json!({ "query": ENDPOINT_QUERY }).to_string())
            .send()
            .await
            .map_err(|error| stream::network(&error))?;
        let body = response
            .text()
            .await
            .map_err(|error| stream::network(&error))?;
        Ok(serde_json::from_str::<Graphql>(&body)
            .ok()
            .and_then(|answer| answer.data)
            .and_then(|data| data.viewer)
            .and_then(|viewer| viewer.copilot_endpoints)
            .and_then(|endpoints| endpoints.api)
            .unwrap_or_else(|| DEFAULT_API_URL.to_owned()))
    }
}

/// Os headers com a identidade do Trama nos pedidos ao GitHub (F20). O `accept` faz o GitHub
/// responder em JSON, e não em formulário.
fn identity() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
    headers.insert(USER_AGENT_HEADER, HeaderValue::from_static(USER_AGENT));
    headers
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
