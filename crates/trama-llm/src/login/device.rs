//! O device flow (RFC 8628) dos logins com código de dispositivo, o do Grok e o do GitHub
//! Copilot: o pedido do código e as consultas ao emissor até a autorização.

use std::time::Duration;

use reqwest::header::HeaderMap;
use serde::Deserialize;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::oauth::{self, Answer, TokenResponse};
use super::{DevicePolling, Gate, LoginError, SignIn};
use crate::credentials::ProviderId;

/// O `grant_type` das consultas (RFC 8628, 3.4).
const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";

/// Um passo do device flow: o que foi pedido, ou o login indisponível porque o emissor recusou o
/// cliente (F20).
pub(crate) enum Step<T> {
    Done(T),
    Refused(SignIn),
}

/// A autorização de dispositivo que o emissor devolve.
#[derive(Deserialize)]
pub(crate) struct DeviceAuthorization {
    pub(crate) device_code: String,
    pub(crate) user_code: String,
    pub(crate) verification_uri: String,
    #[serde(default)]
    pub(crate) verification_uri_complete: Option<String>,
    pub(crate) expires_in: u64,
    #[serde(default)]
    pub(crate) interval: Option<u64>,
}

/// O emissor de um login com código de dispositivo.
pub(crate) struct Issuer<'a> {
    pub(crate) provider: ProviderId,
    pub(crate) client_id: &'a str,
    pub(crate) gate: &'a Gate,
    pub(crate) client: &'a reqwest::Client,
    /// Os headers de identidade em todo pedido ao emissor.
    pub(crate) headers: &'a HeaderMap,
}

impl Issuer<'_> {
    /// Pede o código de dispositivo em `url`, com o `client_id` e o `scope`.
    pub(crate) async fn authorize(
        &self,
        url: &str,
        scope: &str,
        cancel: &CancellationToken,
    ) -> Result<Step<DeviceAuthorization>, LoginError> {
        let fields = [("client_id", self.client_id), ("scope", scope)];
        let body = match self.post(url, &fields, cancel).await? {
            Step::Done(body) => body,
            Step::Refused(refused) => return Ok(Step::Refused(refused)),
        };
        let invalid = |message: String| LoginError::Issuer {
            provider: self.provider.clone(),
            status: None,
            message,
        };
        let authorization: DeviceAuthorization = serde_json::from_str(&body)
            .map_err(|error| invalid(format!("autorização de dispositivo ilegível: {error}")))?;
        if authorization.device_code.is_empty()
            || authorization.user_code.is_empty()
            || authorization.verification_uri.is_empty()
        {
            return Err(invalid("autorização de dispositivo incompleta".to_owned()));
        }
        Ok(Step::Done(authorization))
    }

    /// Consulta `token_url` até a pessoa autorizar ou recusar, o prazo vencer ou `cancel`
    /// disparar. Espera o intervalo do emissor (ou o padrão), nunca menos que o mínimo, e soma o
    /// passo a cada `slow_down`.
    pub(crate) async fn poll(
        &self,
        token_url: &str,
        authorization: &DeviceAuthorization,
        polling: DevicePolling,
        deadline: Instant,
        cancel: &CancellationToken,
    ) -> Result<Step<TokenResponse>, LoginError> {
        let fields = [
            ("grant_type", DEVICE_GRANT),
            ("device_code", authorization.device_code.as_str()),
            ("client_id", self.client_id),
        ];
        let mut interval = authorization
            .interval
            .map_or(polling.default_interval, Duration::from_secs)
            .max(polling.minimum_interval);
        loop {
            tokio::select! {
                () = cancel.cancelled() => return Err(LoginError::Cancelled),
                () = tokio::time::sleep(interval) => {}
            }
            if Instant::now() >= deadline {
                return Err(self.expired());
            }
            let asking = oauth::post_form(self.client, token_url, self.headers, &fields);
            let answer = tokio::select! {
                () = cancel.cancelled() => return Err(LoginError::Cancelled),
                answer = asking => answer.map_err(|error| super::network(self.provider.clone(), &error))?,
            };
            match answer {
                Answer::Success(body) => {
                    return super::tokens(self.provider.clone(), &body).map(Step::Done);
                }
                Answer::Error(error) => match error.error.as_str() {
                    "authorization_pending" => {}
                    "slow_down" => interval += polling.slow_down_step,
                    "expired_token" => return Err(self.expired()),
                    _ => {
                        return super::rejection(self.provider.clone(), self.gate, error)
                            .map(Step::Refused);
                    }
                },
                Answer::Other { status, body } => {
                    return Err(super::issuer(self.provider.clone(), status, body));
                }
            }
        }
    }

    /// O corpo de sucesso de um formulário ao emissor.
    async fn post(
        &self,
        url: &str,
        fields: &[(&str, &str)],
        cancel: &CancellationToken,
    ) -> Result<Step<String>, LoginError> {
        let asking = oauth::post_form(self.client, url, self.headers, fields);
        let answer = tokio::select! {
            () = cancel.cancelled() => return Err(LoginError::Cancelled),
            answer = asking => answer.map_err(|error| super::network(self.provider.clone(), &error))?,
        };
        match answer {
            Answer::Success(body) => Ok(Step::Done(body)),
            Answer::Error(error) => {
                super::rejection(self.provider.clone(), self.gate, error).map(Step::Refused)
            }
            Answer::Other { status, body } => {
                Err(super::issuer(self.provider.clone(), status, body))
            }
        }
    }

    fn expired(&self) -> LoginError {
        LoginError::Expired {
            provider: self.provider.clone(),
        }
    }
}
