//! O access token de um login por assinatura, a cada request: o guardado, enquanto faltarem mais
//! de 300 s para ele expirar, senão um novo, renovado direto no emissor com
//! `grant_type=refresh_token` e guardado de volta (F18).
//!
//! A referência renova num servidor dela; o Trama, sem nuvem, guarda o refresh token localmente
//! e renova no emissor. É a divergência obrigatória da F18.

use std::sync::Arc;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use trama_core::{Clock, FailureCategory, SystemClock, Timestamp};

use super::oauth::{self, Answer, OAuthError, TokenResponse};
use crate::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use crate::request_credential::Bearer;
use crate::{Failure, failure, stream};

/// Até quanto antes de expirar o access token guardado vale.
const EXPIRY_MARGIN_MILLIS: i64 = 300_000;

/// A conta que uma resposta de tokens traz, quando o provider manda a conta em header.
pub type AccountOf = fn(&TokenResponse) -> Option<String>;

/// O login de um provider, para os requests dele.
pub struct Subscription {
    provider: ProviderId,
    credentials: Arc<Credentials>,
    /// O emissor configurado e o caminho do endpoint de token.
    issuer: String,
    token_path: &'static str,
    client_id: String,
    /// Os headers de identidade nos pedidos ao emissor.
    identity: HeaderMap,
    /// O header que leva a conta nos requests, quando o provider pede.
    account_header: Option<HeaderName>,
    account_of: AccountOf,
    client: crate::http::Client,
    /// Uma renovação por vez: o emissor pode trocar o refresh token, e duas renovações com o
    /// mesmo token perderiam uma à outra.
    renewing: tokio::sync::Mutex<()>,
}

impl Subscription {
    pub(crate) fn new(
        provider: ProviderId,
        credentials: Arc<Credentials>,
        issuer: String,
        token_path: &'static str,
        client_id: String,
        identity: HeaderMap,
    ) -> Self {
        Self {
            provider,
            credentials,
            issuer,
            token_path,
            client_id,
            identity,
            account_header: None,
            account_of: |_| None,
            client: crate::http::client(crate::http::CONNECT_TIMEOUT),
            renewing: tokio::sync::Mutex::new(()),
        }
    }

    /// Manda a conta guardada em `header`, lendo a conta nova de cada renovação com `account_of`.
    pub(crate) fn with_account(mut self, header: &'static str, account_of: AccountOf) -> Self {
        self.account_header = Some(HeaderName::from_static(header));
        self.account_of = account_of;
        self
    }

    /// O access token do request, com o header da conta.
    pub(crate) async fn bearer(&self) -> Result<Bearer, Failure> {
        let _renewing = self.renewing.lock().await;
        let provider = &self.provider;
        let mut tokens = match self.stored().await? {
            Some(Credential::OAuth(tokens)) => tokens,
            Some(Credential::ApiKey { .. }) => {
                return Err(authentication(format!(
                    "a credencial guardada para {provider} é uma chave de API, não um login"
                )));
            }
            None => {
                return Err(authentication(format!(
                    "nenhum login do {provider}: entre com a conta"
                )));
            }
        };
        let issuer = tokens.issuer_url.get_or_insert_with(|| self.issuer.clone());
        let token_url = format!("{issuer}{}", self.token_path);
        let renewal = Renewal {
            provider,
            credentials: &self.credentials,
            client: &self.client,
            token_url: &token_url,
            client_id: &self.client_id,
            identity: &self.identity,
            account_of: self.account_of,
        };
        let (key, tokens) = renewal.current(tokens).await?;
        let mut headers = HeaderMap::new();
        if let (Some(header), Some(account)) = (&self.account_header, &tokens.account_id)
            && let Ok(value) = HeaderValue::from_str(account)
        {
            headers.insert(header.clone(), value);
        }
        Ok(Bearer { key, headers })
    }

    /// O login guardado, lido fora do runtime: o keychain pode esperar a pessoa.
    async fn stored(&self) -> Result<Option<Credential>, Failure> {
        let credentials = self.credentials.clone();
        let provider = self.provider.clone();
        let reading = tokio::task::spawn_blocking(move || credentials.get(&provider));
        match reading.await {
            Ok(stored) => stored.map_err(|error| {
                authentication(format!(
                    "não foi possível ler o login do {}: {error}",
                    self.provider
                ))
            }),
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }
}

/// Onde um login guardado é renovado: o endpoint de token do emissor, com o client id e os
/// headers de identidade. Serve a todo login por assinatura; quem chama faz uma renovação por vez.
pub struct Renewal<'a> {
    pub(crate) provider: &'a ProviderId,
    pub(crate) credentials: &'a Arc<Credentials>,
    pub(crate) client: &'a crate::http::Client,
    pub(crate) token_url: &'a str,
    pub(crate) client_id: &'a str,
    pub(crate) identity: &'a HeaderMap,
    /// A conta que a resposta traz; sem ela, fica a conta anterior.
    pub(crate) account_of: AccountOf,
}

impl Renewal<'_> {
    /// O access token que vale por mais de 300 s, com os tokens de onde ele veio: o guardado, ou
    /// um renovado no emissor e guardado de volta.
    pub(crate) async fn current(
        &self,
        tokens: OAuthTokens,
    ) -> Result<(String, OAuthTokens), Failure> {
        let tokens = match &tokens.access_token {
            Some(_) if fresh(tokens.expires_at) => tokens,
            _ => self.renew(tokens).await?,
        };
        let key = tokens
            .access_token
            .clone()
            .ok_or_else(|| authentication("o emissor não devolveu access token".to_owned()))?;
        Ok((key, tokens))
    }

    /// Renova o access token no emissor e guarda os tokens novos. O refresh token e a conta
    /// anteriores ficam quando o emissor não manda outros.
    async fn renew(&self, previous: OAuthTokens) -> Result<OAuthTokens, Failure> {
        let provider = self.provider;
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", previous.refresh_token.as_str()),
            ("client_id", self.client_id),
        ];
        let answer = oauth::post_form(self.client, self.token_url, self.identity, &fields)
            .await
            .map_err(|error| stream::network(&error))?;
        let tokens: TokenResponse = match answer {
            Answer::Success(body) => serde_json::from_str(&body).map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("resposta ilegível do emissor do {provider}: {error}"),
                )
            })?,
            Answer::Error(error) => return Err(self.refused(&error)),
            Answer::Other { status, body } => {
                return Err(Failure::new(
                    failure::from_http_status(status, &body),
                    Some(status),
                    format!("o emissor do {provider} não renovou o login: {body}"),
                ));
            }
        };
        let account = (self.account_of)(&tokens);
        let renewed = super::kept(provider.clone(), &tokens, Some(&previous), account)
            .map_err(|error| authentication(error.to_string()))?;
        // O login renovado vale, mas sem gravá-lo o próximo request não o acha (F35).
        super::keep(self.credentials, provider.clone(), renewed.clone())
            .await
            .map_err(|error| {
                Failure::new(
                    FailureCategory::Internal,
                    None,
                    format!("não foi possível guardar o login renovado do {provider}: {error}"),
                )
            })?;
        Ok(renewed)
    }

    /// A falha de um erro OAuth na renovação. O login vencido, o cliente recusado e o pedido
    /// recusado são `Authentication`, para a pessoa entrar de novo; o emissor fora do ar segue o
    /// status. O GitHub manda o erro com status 200.
    fn refused(&self, error: &OAuthError) -> Failure {
        let provider = self.provider;
        let reason = error.reason();
        let unavailable = error
            .status
            .filter(|&status| status == 429 || status >= 500);
        let (category, message) =
            if matches!(error.error.as_str(), "invalid_grant" | "bad_refresh_token") {
                (
                    FailureCategory::Authentication,
                    format!(
                        "o login do {provider} expirou ou foi revogado; entre de novo: {reason}"
                    ),
                )
            } else if error.refuses_client() {
                (
                    FailureCategory::Authentication,
                    format!("o {provider} recusou o cliente do Trama: {reason}"),
                )
            } else if let Some(status) = unavailable {
                (
                    failure::from_http_status(status, ""),
                    format!("o emissor do {provider} não renovou o login: {reason}"),
                )
            } else {
                (
                    FailureCategory::Authentication,
                    format!(
                        "o emissor do {provider} recusou renovar o login; entre de novo: {reason}"
                    ),
                )
            };
        Failure::new(category, error.status, message)
    }
}

/// Se o access token que expira em `expires_at` vale por mais de 300 s. Um token sem expiração
/// conhecida não vale: é renovado.
pub fn fresh(expires_at: Option<Timestamp>) -> bool {
    expires_at.is_some_and(|expires_at| {
        expires_at.as_millis()
            > SystemClock
                .now()
                .as_millis()
                .saturating_add(EXPIRY_MARGIN_MILLIS)
    })
}

fn authentication(message: String) -> Failure {
    Failure::new(FailureCategory::Authentication, None, message)
}
