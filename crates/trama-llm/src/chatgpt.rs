//! O ChatGPT por assinatura: o login pelo navegador (OAuth com PKCE) e o provider no backend do
//! Codex (F17, F18).

use std::fmt;
use std::sync::Arc;

use reqwest::header::{HeaderMap, HeaderValue, USER_AGENT};
use tokio_util::sync::CancellationToken;

use crate::credentials::{CredentialError, Credentials, OAuthTokens, ProviderId};
use crate::login::callback::{CALLBACK_PATH, Callback, Returned};
use crate::login::oauth::{self, Answer, OAuthError, TokenResponse};
use crate::login::pkce::{self, Pkce};
use crate::login::{self, Availability, Gate, LoginError, ORIGINATOR, SignIn};

/// O emissor OAuth da OpenAI.
pub const DEFAULT_ISSUER: &str = "https://auth.openai.com";

/// O client id público que a referência usa no login do ChatGPT. O Trama não tem app registrado
/// na OpenAI; o emissor pode recusá-lo (F20).
pub const DEFAULT_CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";

/// As portas do retorno do navegador, em ordem: a 1457 é a reserva da 1455.
pub const CALLBACK_PORTS: [u16; 2] = [1455, 1457];

/// O que o login pede à conta.
const SCOPE: &str = "openid profile email offline_access";

/// A claim do JWT da OpenAI com a conta do ChatGPT.
const AUTH_CLAIM: &str = "https://api.openai.com/auth";

const PROVIDER: ProviderId = ProviderId::ChatGpt;

/// O login do ChatGPT pelo navegador.
///
/// O Trama abre um retorno local em `localhost:1455` (ou na 1457), quem chama abre a página de
/// autorização no navegador, e o code que volta é trocado pelos tokens no emissor. O refresh
/// token, a conta e o access token ficam nas credenciais cifradas.
///
/// Os clones dividem a disponibilidade: um emissor que recusa o cliente desliga o login em todos.
#[derive(Clone)]
pub struct ChatGptLogin {
    credentials: Arc<Credentials>,
    issuer: String,
    client_id: String,
    callback_ports: Vec<u16>,
    client: reqwest::Client,
    gate: Gate,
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
    /// O login no emissor da OpenAI, com o client id padrão, guardando os tokens em
    /// `credentials`.
    pub fn new(credentials: Arc<Credentials>) -> Self {
        ChatGptLogin {
            credentials,
            issuer: DEFAULT_ISSUER.to_owned(),
            client_id: DEFAULT_CLIENT_ID.to_owned(),
            callback_ports: CALLBACK_PORTS.to_vec(),
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            gate: Gate::default(),
        }
    }

    /// Troca o emissor (`https://auth.openai.com`), para o servidor local dos testes.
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

    /// Troca as portas do retorno local, tentadas em ordem.
    pub fn with_callback_ports(mut self, ports: impl IntoIterator<Item = u16>) -> Self {
        self.callback_ports = ports.into_iter().collect();
        self
    }

    /// Se o login está disponível, ou o motivo de não estar.
    pub fn availability(&self) -> Availability {
        self.gate.availability()
    }

    /// Entra com a conta do ChatGPT.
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
        let pkce = Pkce::generate();
        let state = pkce::state();
        let callback = Callback::bind(&self.callback_ports).await?;
        let redirect_uri = format!("http://localhost:{}{CALLBACK_PATH}", callback.port());
        open_browser(
            self.authorize_url(&redirect_uri, &pkce.challenge, &state)
                .as_str(),
        );
        let code = match callback.wait(&state, &cancel).await? {
            Returned::Code(code) => code,
            Returned::Error { error, description } => {
                return login::rejection(
                    PROVIDER,
                    &self.gate,
                    OAuthError {
                        status: 0,
                        error,
                        error_description: description,
                    },
                );
            }
        };
        let token_url = format!("{}/oauth/token", self.issuer);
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
        let kept = kept_tokens(&tokens, None)?;
        let account_id = kept.account_id.clone();
        login::keep(&self.credentials, PROVIDER, kept).await?;
        Ok(SignIn::SignedIn { account_id })
    }

    /// Sai da conta: apaga os tokens guardados.
    pub fn sign_out(&self) -> Result<(), CredentialError> {
        self.credentials.remove(&PROVIDER)
    }

    /// A página de autorização, com o PKCE e o `state`.
    fn authorize_url(&self, redirect_uri: &str, challenge: &str, state: &str) -> url::Url {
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
        .expect("o emissor é um endereço")
    }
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

/// A conta do ChatGPT na claim da OpenAI do JWT.
fn account_id(token: &str) -> Option<String> {
    let claims = oauth::claims(token)?;
    let account = claims
        .get(AUTH_CLAIM)?
        .get("chatgpt_account_id")?
        .as_str()?;
    Some(account.to_owned())
}
