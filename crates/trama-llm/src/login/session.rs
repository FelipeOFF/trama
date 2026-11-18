//! O access token de um login por assinatura, a cada request: o guardado, enquanto faltarem mais
//! de 300 s para ele expirar, senão um novo, renovado direto no emissor com
//! `grant_type=refresh_token` e guardado de volta (F18).
//!
//! A referência renova num servidor dela; o Trama, sem nuvem, guarda o refresh token localmente
//! e renova no emissor. É a divergência obrigatória da F18.

use std::sync::Arc;
use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use trama_core::{Clock, FailureCategory, SystemClock};

use super::oauth::{self, Answer, OAuthError, TokenResponse};
use crate::auth::Bearer;
use crate::credentials::{Credential, Credentials, OAuthTokens, ProviderId};
use crate::{Failure, failure, stream};

/// Até quanto antes de expirar o access token guardado vale.
const EXPIRY_MARGIN: Duration = Duration::from_secs(300);

/// A conta que uma resposta de tokens traz, quando o provider manda a conta em header.
pub(crate) type AccountOf = fn(&TokenResponse) -> Option<String>;

/// O login de um provider, para os requests dele.
pub(crate) struct Subscription {
    provider: ProviderId,
    credentials: Arc<Credentials>,
    /// O endpoint de token do emissor.
    token_url: String,
    client_id: String,
    /// Os headers de identidade nos pedidos ao emissor.
    identity: HeaderMap,
    /// O header que leva a conta nos requests, quando o provider pede.
    account_header: Option<HeaderName>,
    account_of: AccountOf,
    client: reqwest::Client,
    /// Uma renovação por vez: o emissor pode trocar o refresh token, e duas renovações com o
    /// mesmo token perderiam uma à outra.
    renewing: tokio::sync::Mutex<()>,
}

impl Subscription {
    pub(crate) fn new(
        provider: ProviderId,
        credentials: Arc<Credentials>,
        token_url: String,
        client_id: String,
        identity: HeaderMap,
    ) -> Self {
        Subscription {
            provider,
            credentials,
            token_url,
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
        let tokens = match self.stored().await? {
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
        let tokens = match fresh(&tokens) {
            Some(_) => tokens,
            None => self.renew(tokens).await?,
        };
        let key = tokens
            .access_token
            .clone()
            .expect("o token fresco ou renovado tem access token");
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

    /// Renova o access token no emissor e guarda os tokens novos.
    async fn renew(&self, previous: OAuthTokens) -> Result<OAuthTokens, Failure> {
        let provider = &self.provider;
        let fields = [
            ("grant_type", "refresh_token"),
            ("refresh_token", previous.refresh_token.as_str()),
            ("client_id", self.client_id.as_str()),
        ];
        let answer = oauth::post_form(&self.client, &self.token_url, &self.identity, &fields)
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
            .expect("com os tokens anteriores, sempre há refresh token");
        super::keep(&self.credentials, provider.clone(), renewed.clone())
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

    /// A falha de um erro OAuth na renovação: o login vencido ou o cliente recusado são
    /// `Authentication`; o resto segue o status.
    fn refused(&self, error: &OAuthError) -> Failure {
        let provider = &self.provider;
        let reason = error.reason();
        let (category, message) = if error.error == "invalid_grant" {
            (
                FailureCategory::Authentication,
                format!("o login do {provider} expirou ou foi revogado; entre de novo: {reason}"),
            )
        } else if error.refuses_client() {
            (
                FailureCategory::Authentication,
                format!("o {provider} recusou o cliente do Trama: {reason}"),
            )
        } else {
            (
                error.status.map_or(FailureCategory::Unknown, |status| {
                    failure::from_http_status(status, "")
                }),
                format!("o emissor do {provider} não renovou o login: {reason}"),
            )
        };
        Failure::new(category, error.status, message)
    }
}

/// O access token guardado, se ele vale por mais de 300 s.
fn fresh(tokens: &OAuthTokens) -> Option<&str> {
    let expires_at = tokens.expires_at?.as_millis();
    let margin = i64::try_from(EXPIRY_MARGIN.as_millis()).expect("300 s cabem em i64");
    (expires_at > SystemClock.now().as_millis().saturating_add(margin))
        .then_some(tokens.access_token.as_deref())
        .flatten()
}

fn authentication(message: String) -> Failure {
    Failure::new(FailureCategory::Authentication, None, message)
}
