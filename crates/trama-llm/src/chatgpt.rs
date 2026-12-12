//! O `ChatGPT` por assinatura: o login pelo navegador (OAuth com PKCE) e o provider no backend do
//! Codex (F17, F18).

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use tokio_util::sync::CancellationToken;

use crate::credentials::{Credentials, OAuthTokens, ProviderId};
use crate::headers::THREAD_ID;
use crate::login::callback::{CALLBACK_PATH, Callback, Returned};
use crate::login::oauth::{self, Answer, OAuthError, TokenResponse};
use crate::login::pkce::{self, Pkce};
use crate::login::session::Subscription;
use crate::login::{self, Availability, Gate, LoginError, ORIGINATOR, SignIn};
use crate::openai::Dialect;
use crate::request_credential::RequestCredential;
use crate::{EventStream, ModelsFuture, OpenAi, Provider, Request, RetryPolicy};

/// O emissor OAuth da `OpenAI`.
pub const DEFAULT_ISSUER: &str = "https://auth.openai.com";

/// O client id público que a referência usa no login do `ChatGPT`. O Trama não tem app registrado
/// na `OpenAI`; o emissor pode recusá-lo (F20).
pub const DEFAULT_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// As portas do retorno do navegador, em ordem: a 1457 é a reserva da 1455.
pub const CALLBACK_PORTS: [u16; 2] = [1455, 1457];

/// O backend do Codex, onde os turnos do `ChatGPT` vão pela Responses.
pub const DEFAULT_BASE_URL: &str = "https://chatgpt.com/backend-api/codex";

/// O WebSocket da Responses no backend do Codex.
pub const DEFAULT_WEBSOCKET_URL: &str = "wss://chatgpt.com/backend-api/codex/responses";

/// O que o login pede à conta.
const SCOPE: &str = "openid profile email offline_access";
const TOKEN_PATH: &str = "/oauth/token";

/// A claim do JWT da `OpenAI` com a conta do `ChatGPT`.
const AUTH_CLAIM: &str = "https://api.openai.com/auth";

const PROVIDER: ProviderId = ProviderId::ChatGpt;

/// O login do `ChatGPT` pelo navegador.
///
/// O Trama abre um retorno local em `localhost:1455` (ou na 1457), quem chama abre a página de
/// autorização no navegador, e o code que volta é trocado pelos tokens no emissor. O refresh
/// token, a conta e o access token ficam nas credenciais cifradas.
///
/// Os clones dividem a disponibilidade, porque um emissor que recusa o cliente desliga o login em
/// todos, e a renovação do access token, que os providers do login fazem uma por vez.
#[derive(Clone)]
pub struct ChatGptLogin {
    credentials: Arc<Credentials>,
    issuer: String,
    client_id: String,
    callback_ports: Vec<u16>,
    client: crate::http::Client,
    gate: Gate,
    subscription: Arc<Subscription>,
}

impl fmt::Debug for ChatGptLogin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatGptLogin")
            .field("issuer", &self.issuer)
            .field("client_id", &self.client_id)
            .field("callback_ports", &self.callback_ports)
            .field("availability", &self.gate.availability())
            .finish_non_exhaustive()
    }
}

impl ChatGptLogin {
    /// O login no emissor da `OpenAI`, com o client id padrão, guardando os tokens em
    /// `credentials`.
    pub fn new(credentials: Arc<Credentials>) -> Self {
        let issuer = DEFAULT_ISSUER.to_owned();
        let client_id = DEFAULT_CLIENT_ID.to_owned();
        Self {
            subscription: subscription(&credentials, &issuer, &client_id),
            credentials,
            issuer,
            client_id,
            callback_ports: CALLBACK_PORTS.to_vec(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            gate: Gate::default(),
        }
    }

    /// Troca o emissor (`https://auth.openai.com`), para o servidor local dos testes.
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

    /// Troca as portas do retorno local, tentadas em ordem.
    #[must_use]
    pub fn with_callback_ports(mut self, ports: impl IntoIterator<Item = u16>) -> Self {
        self.callback_ports = ports.into_iter().collect();
        self
    }

    /// Se o login está disponível, ou o motivo de não estar.
    pub fn availability(&self) -> Availability {
        self.gate.availability()
    }

    /// Entra com a conta do `ChatGPT`.
    ///
    /// `open_browser` recebe a página de autorização, para abrir no navegador; o login espera o
    /// navegador voltar ao retorno local até `cancel` disparar ou outro login pedir a porta.
    pub async fn sign_in(
        &self,
        open_browser: impl FnOnce(&str) + Send,
        cancel: CancellationToken,
    ) -> Result<SignIn, LoginError> {
        if let Some(reason) = self.gate.reason() {
            return Ok(SignIn::Unavailable { reason });
        }
        let pkce = Pkce::generate()?;
        let state = pkce::state()?;
        let callback = Callback::bind(&self.callback_ports).await?;
        let redirect_uri = format!("http://localhost:{}{CALLBACK_PATH}", callback.port());
        open_browser(
            self.authorize_url(&redirect_uri, &pkce.challenge, &state)?
                .as_str(),
        );
        let code = match callback.wait(&state, &cancel).await? {
            Returned::Code(code) => code,
            Returned::Error { error, description } => {
                return login::rejection(
                    PROVIDER,
                    &self.gate,
                    OAuthError {
                        status: None,
                        error,
                        error_description: description,
                        display_reason: None,
                    },
                );
            }
        };
        let token_url = format!("{}{TOKEN_PATH}", self.issuer);
        let headers = identity();
        let fields = [
            ("grant_type", "authorization_code"),
            ("client_id", &self.client_id),
            ("code", &code),
            ("redirect_uri", &redirect_uri),
            ("code_verifier", &pkce.verifier),
        ];
        let exchange = oauth::post_form(&self.client, &token_url, &headers, &fields);
        let answer = tokio::select! {
            () = cancel.cancelled() => return Err(LoginError::Cancelled),
            answer = exchange => answer.map_err(|error| login::network(PROVIDER, &error))?,
        };
        let tokens = match answer {
            Answer::Success(body) => login::tokens(PROVIDER, &body)?,
            Answer::Error(error) => return login::rejection(PROVIDER, &self.gate, error),
            Answer::Other { status, body } => return Err(login::issuer(PROVIDER, status, body)),
        };
        let kept = kept_tokens(&tokens, None)?.with_issuer(self.issuer.as_str());
        let account_id = kept.account_id.clone();
        login::keep(&self.credentials, PROVIDER, kept).await?;
        Ok(SignIn::SignedIn { account_id })
    }

    /// Sai da conta: apaga os tokens guardados. Sem login, não faz nada.
    pub async fn sign_out(&self) -> Result<(), LoginError> {
        login::forget(&self.credentials, PROVIDER).await
    }

    /// O provider que responde com a assinatura deste login, renovando o access token neste
    /// emissor, com este client id. Os providers do mesmo login renovam um de cada vez: o segundo
    /// usa o token que o primeiro renovou.
    pub fn provider(&self) -> ChatGpt {
        ChatGpt::new(self.subscription.clone())
    }

    /// A página de autorização, com o PKCE e o `state`.
    fn authorize_url(
        &self,
        redirect_uri: &str,
        challenge: &str,
        state: &str,
    ) -> Result<url::Url, LoginError> {
        url::Url::parse_with_params(
            &format!("{}/oauth/authorize", self.issuer),
            [
                ("response_type", "code"),
                ("client_id", self.client_id.as_str()),
                ("redirect_uri", redirect_uri),
                ("scope", SCOPE),
                ("code_challenge", challenge),
                ("code_challenge_method", "S256"),
                ("id_token_add_organizations", "true"),
                ("codex_cli_simplified_flow", "true"),
                ("state", state),
                ("originator", ORIGINATOR),
            ],
        )
        .map_err(|error| LoginError::Issuer {
            provider: PROVIDER,
            status: None,
            message: format!("endereço inválido do emissor: {error}"),
        })
    }
}

/// O `ChatGPT` por assinatura: a Responses no backend do Codex, por WebSocket numa thread e por SSE
/// no resto, como o provider [`OpenAi`] (F23).
///
/// Cada request leva o access token do login, renovado no emissor quando faltam menos de 300 s
/// para ele expirar, a conta (`chatgpt-account-id`) e, numa thread, `session-id` e `thread-id`.
/// Os modelos vêm do catálogo do mesmo backend.
#[derive(Clone)]
pub struct ChatGpt {
    responses: OpenAi,
    subscription: Arc<Subscription>,
}

impl fmt::Debug for ChatGpt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ChatGpt")
            .field("responses", &self.responses)
            .finish_non_exhaustive()
    }
}

impl ChatGpt {
    fn new(subscription: Arc<Subscription>) -> Self {
        let mut responses =
            OpenAi::with_credential(RequestCredential::Subscription(subscription.clone()))
                .with_base_url(DEFAULT_BASE_URL)
                .with_websocket_url(DEFAULT_WEBSOCKET_URL);
        responses.set_dialect(Dialect::Codex);
        for (name, value) in [
            ("originator", ORIGINATOR),
            ("openai-beta", "responses=experimental"),
            ("session-id", THREAD_ID),
            ("thread-id", THREAD_ID),
            ("user-agent", login::USER_AGENT),
        ] {
            responses.add_static_header(name, value);
        }
        Self {
            responses,
            subscription,
        }
    }

    /// Troca o endereço do backend (`…/backend-api/codex`), dos turnos e do catálogo, para o
    /// servidor local dos testes.
    #[must_use]
    pub fn with_base_url(mut self, base_url: impl Into<String>) -> Self {
        self.responses = self.responses.with_base_url(base_url);
        self
    }

    /// Troca o endereço do WebSocket (`wss://…/codex/responses`). Liga o WebSocket, se estava
    /// desligado.
    #[must_use]
    pub fn with_websocket_url(mut self, url: impl Into<String>) -> Self {
        self.responses = self.responses.with_websocket_url(url);
        self
    }

    /// Desliga o WebSocket: todo request vai por SSE.
    #[must_use]
    pub fn without_websocket(mut self) -> Self {
        self.responses = self.responses.without_websocket();
        self
    }

    /// Lê as variáveis de ambiente com `lookup`; a [`crate::openai::DISABLE_WEBSOCKET_VARIABLE`] desliga
    /// o WebSocket aqui também.
    #[must_use]
    pub fn with_env(
        mut self,
        lookup: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Self {
        self.responses = self.responses.with_env(lookup);
        self
    }

    /// Troca quanto o provider espera a conexão abrir; o padrão é 10 s.
    #[must_use]
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.responses = self.responses.with_connect_timeout(connect_timeout);
        self
    }

    /// Troca a política de retry.
    #[must_use]
    pub fn with_retry(mut self, retry: RetryPolicy) -> Self {
        self.responses = self.responses.with_retry(retry);
        self
    }
}

impl Provider for ChatGpt {
    /// Os modelos do catálogo do backend do Codex, com as capacidades da tabela fixa por cima,
    /// inclusive os que só existem na assinatura (F30).
    fn models(&self) -> ModelsFuture<'_> {
        Box::pin(async {
            let bearer = self.subscription.bearer().await?;
            self.responses.backend_models(bearer).await
        })
    }

    fn stream(&self, request: Request, cancel: CancellationToken) -> EventStream {
        self.responses.stream(request, cancel)
    }
}

/// O login guardado, renovado em `issuer` com `client_id`, com a conta do JWT em header.
fn subscription(
    credentials: &Arc<Credentials>,
    issuer: &str,
    client_id: &str,
) -> Arc<Subscription> {
    let subscription = Subscription::new(
        PROVIDER,
        credentials.clone(),
        issuer.to_owned(),
        TOKEN_PATH,
        client_id.to_owned(),
        identity(),
    )
    .with_account("chatgpt-account-id", |tokens| {
        account_id(&tokens.access_token).or_else(|| tokens.id_token.as_deref().and_then(account_id))
    });
    Arc::new(subscription)
}

/// Os headers com a identidade do Trama nos pedidos ao emissor (F20).
fn identity() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(login::USER_AGENT));
    headers.insert("originator", HeaderValue::from_static(ORIGINATOR));
    headers
}

/// Os tokens para guardar, com a conta do JWT (ou a anterior).
fn kept_tokens(
    tokens: &TokenResponse,
    previous: Option<&OAuthTokens>,
) -> Result<OAuthTokens, LoginError> {
    let account = account_id(&tokens.access_token)
        .or_else(|| tokens.id_token.as_deref().and_then(account_id));
    login::kept(PROVIDER, tokens, previous, account)
}

/// A conta do `ChatGPT` na claim da `OpenAI` do JWT.
fn account_id(token: &str) -> Option<String> {
    let claims = oauth::claims(token)?;
    let account = claims
        .get(AUTH_CLAIM)?
        .get("chatgpt_account_id")?
        .as_str()?;
    Some(account.to_owned())
}
