//! Os logins por assinatura (F18): o do `ChatGPT` pelo navegador ([`crate::chatgpt`]) e os do Grok
//! e do GitHub Copilot com um código de dispositivo ([`crate::grok`], [`crate::copilot`]).
//!
//! Os dois guardam o refresh token nas credenciais cifradas, e o provider renova o access token
//! direto no emissor, com `grant_type=refresh_token`, quando faltam menos de 300 s para ele
//! expirar. Abrir o navegador e mostrar o código são callbacks de quem chama: a interface vem
//! depois.
//!
//! Os headers dos logins e dos requests levam a identidade do Trama (F20). Um emissor que recusa
//! o cliente deixa o login indisponível, com o motivo, em vez de um erro.

pub(crate) mod callback;
pub(crate) mod device;
pub(crate) mod oauth;
pub(crate) mod pkce;
pub(crate) mod session;

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use crate::credentials::{Credential, CredentialError, Credentials, OAuthTokens, ProviderId};
use oauth::{OAuthError, TokenResponse};

/// O `user-agent` dos logins e dos requests por assinatura.
pub(crate) const USER_AGENT: &str = concat!("Trama/", env!("CARGO_PKG_VERSION"));

/// A versão de cliente que os emissores e backends pedem em header.
pub(crate) const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// O `originator` do Trama, no login do `ChatGPT` e nos requests ao backend do Codex.
pub(crate) const ORIGINATOR: &str = "trama";

/// Como um login terminou sem erro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignIn {
    /// A pessoa entrou, e os tokens ficaram guardados.
    SignedIn {
        /// A conta no emissor, quando ele informa uma.
        account_id: Option<String>,
    },
    /// O emissor recusou o cliente do Trama: o login fica indisponível, com o motivo (F20).
    Unavailable {
        /// O motivo, para mostrar com a ação desligada.
        reason: String,
    },
}

/// Se a ação de login está disponível.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Availability {
    Available,
    /// O emissor recusou o cliente; o login fica desligado com o motivo.
    Unavailable {
        reason: String,
    },
}

/// Por que um login não terminou.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum LoginError {
    /// O sistema não forneceu entropia para proteger o login.
    #[error("não foi possível sortear os dados de segurança do login: {0}")]
    Random(#[from] getrandom::Error),
    /// Quem chamou cancelou, ou outro login pediu a porta do callback.
    #[error("o login foi cancelado")]
    Cancelled,
    /// O retorno do navegador trouxe um `state` diferente do pedido.
    #[error(
        "o retorno do login não confere com o pedido (`state` diferente); o login foi abortado"
    )]
    StateMismatch,
    /// A pessoa recusou o acesso na página do emissor.
    #[error("o acesso ao {provider} foi recusado")]
    Denied { provider: ProviderId },
    /// O código de dispositivo expirou antes da autorização.
    #[error("o código do {provider} expirou antes da autorização; entre de novo")]
    Expired { provider: ProviderId },
    /// O emissor não devolveu o refresh token, sem o qual o Trama não renova o login.
    #[error("o {provider} não devolveu um refresh token; entre de novo")]
    NoRefreshToken { provider: ProviderId },
    /// O emissor respondeu com um erro ou com uma resposta que o Trama não entende.
    #[error("o {provider} respondeu ao login com um erro: {message}")]
    Issuer {
        provider: ProviderId,
        status: Option<u16>,
        message: String,
    },
    /// O emissor não respondeu.
    #[error("falha de rede no login do {provider}: {message}")]
    Network {
        provider: ProviderId,
        message: String,
    },
    /// Nenhuma porta do callback local abriu.
    #[error("não foi possível abrir o retorno do login em localhost: {0}")]
    Callback(String),
    /// Os tokens não puderam ser guardados.
    #[error(transparent)]
    Credentials(#[from] CredentialError),
}

/// O código de dispositivo para a pessoa autorizar o Trama em outro lugar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceCode {
    /// O código que a pessoa digita.
    pub user_code: String,
    /// A página onde a pessoa digita o código.
    pub verification_uri: String,
    /// A página com o código já preenchido; sem uma do emissor, como no GitHub, a própria
    /// página de verificação.
    pub verification_uri_complete: String,
    /// Quanto o código vale.
    pub expires_in: Duration,
}

/// As esperas entre as consultas do device flow. Os testes trocam por esperas curtas.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DevicePolling {
    /// A espera quando o emissor não diz o `interval`: 5 s (RFC 8628).
    pub default_interval: Duration,
    /// A menor espera, mesmo quando o emissor pede menos: 1 s, como na referência.
    pub minimum_interval: Duration,
    /// Quanto cada `slow_down` soma à espera: 5 s (RFC 8628).
    pub slow_down_step: Duration,
}

impl Default for DevicePolling {
    fn default() -> Self {
        Self {
            default_interval: Duration::from_secs(5),
            minimum_interval: Duration::from_secs(1),
            slow_down_step: Duration::from_secs(5),
        }
    }
}

/// Se o login está disponível, dividido entre os clones de um login.
#[derive(Debug, Clone, Default)]
pub(crate) struct Gate(Arc<Mutex<Option<String>>>);

impl Gate {
    pub(crate) fn availability(&self) -> Availability {
        let reason = self.lock().clone();
        match reason {
            None => Availability::Available,
            Some(reason) => Availability::Unavailable { reason },
        }
    }

    /// O motivo, quando o login está desligado.
    pub(crate) fn reason(&self) -> Option<String> {
        self.lock().clone()
    }

    /// Desliga o login com o motivo e devolve o resultado que diz isso.
    pub(crate) fn close(&self, reason: String) -> SignIn {
        *self.lock() = Some(reason.clone());
        SignIn::Unavailable { reason }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<String>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// O fim de um login em que o emissor respondeu com um erro OAuth: o cliente recusado desliga o
/// login (F20), a recusa da pessoa é [`LoginError::Denied`], o resto é erro do emissor.
pub(crate) fn rejection(
    provider: ProviderId,
    gate: &Gate,
    error: OAuthError,
) -> Result<SignIn, LoginError> {
    if error.refuses_client() {
        let reason = format!(
            "o {provider} recusou o cliente do Trama: {}",
            error.reason()
        );
        return Ok(gate.close(reason));
    }
    if error.error == "access_denied" {
        return Err(LoginError::Denied { provider });
    }
    Err(LoginError::Issuer {
        provider,
        status: error.status,
        message: error.reason(),
    })
}

/// O erro de um emissor que respondeu fora do formato OAuth.
pub(crate) const fn issuer(provider: ProviderId, status: u16, body: String) -> LoginError {
    LoginError::Issuer {
        provider,
        status: Some(status),
        message: body,
    }
}

/// O erro de um emissor que não respondeu.
pub(crate) fn network(provider: ProviderId, error: &reqwest::Error) -> LoginError {
    LoginError::Network {
        provider,
        message: error.to_string(),
    }
}

/// Os tokens de uma resposta de sucesso do emissor.
pub(crate) fn tokens(provider: ProviderId, body: &str) -> Result<TokenResponse, LoginError> {
    serde_json::from_str(body).map_err(|error| LoginError::Issuer {
        provider,
        status: None,
        message: format!("resposta ilegível: {error}"),
    })
}

/// Os tokens para guardar: o refresh token novo (ou o anterior, quando o emissor não troca), o
/// access token com a expiração, a conta (ou a anterior) e o emissor e a API do login anterior.
pub(crate) fn kept(
    provider: ProviderId,
    tokens: &TokenResponse,
    previous: Option<&OAuthTokens>,
    account: Option<String>,
) -> Result<OAuthTokens, LoginError> {
    let refresh = tokens
        .refresh_token
        .clone()
        .filter(|token| !token.is_empty())
        .or_else(|| previous.map(|previous| previous.refresh_token.clone()))
        .ok_or(LoginError::NoRefreshToken { provider })?;
    let account = account.or_else(|| previous.and_then(|previous| previous.account_id.clone()));
    let mut kept = OAuthTokens::new(refresh).with_access(&tokens.access_token, tokens.expires_at());
    kept.account_id = account;
    if let Some(previous) = previous {
        kept.issuer_url.clone_from(&previous.issuer_url);
        kept.api_url.clone_from(&previous.api_url);
    }
    Ok(kept)
}

/// Apaga o login guardado, fora do runtime: o keychain pode esperar a pessoa. Sem login, não faz
/// nada.
pub(crate) async fn forget(
    credentials: &Arc<Credentials>,
    provider: ProviderId,
) -> Result<(), LoginError> {
    let credentials = credentials.clone();
    let removing = tokio::task::spawn_blocking(move || credentials.remove(&provider));
    match removing.await {
        Ok(removed) => Ok(removed?),
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}

/// Guarda os tokens do login, fora do runtime: o keychain pode esperar a pessoa.
pub(crate) async fn keep(
    credentials: &Arc<Credentials>,
    provider: ProviderId,
    tokens: OAuthTokens,
) -> Result<(), LoginError> {
    let credentials = credentials.clone();
    let saving =
        tokio::task::spawn_blocking(move || credentials.set(&provider, Credential::OAuth(tokens)));
    match saving.await {
        Ok(saved) => Ok(saved?),
        Err(error) => std::panic::resume_unwind(error.into_panic()),
    }
}
