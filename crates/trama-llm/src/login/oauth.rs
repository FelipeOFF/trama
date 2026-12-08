//! O que os emissores OAuth falam: formulário no pedido, tokens ou erro OAuth na resposta.

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use reqwest::header::{CONTENT_TYPE, HeaderMap};
use serde::Deserialize;
use serde_json::Value;
use trama_core::{Clock, SystemClock, Timestamp};

/// A resposta de um endpoint de token.
pub enum Answer {
    /// Status de sucesso, com o corpo.
    Success(String),
    /// Um erro OAuth (RFC 6749, 5.2; RFC 8628, 3.5).
    Error(OAuthError),
    /// Outro status de erro, com o corpo que o emissor mandou.
    Other { status: u16, body: String },
}

/// Um erro OAuth: o código e a descrição.
#[derive(Clone, Deserialize)]
pub struct OAuthError {
    /// O status da resposta do emissor; `None` no erro que volta pelo navegador.
    #[serde(skip)]
    pub(crate) status: Option<u16>,
    pub(crate) error: String,
    #[serde(default)]
    pub(crate) error_description: Option<String>,
    #[serde(skip)]
    pub(crate) display_reason: Option<String>,
}

impl OAuthError {
    /// O motivo para a pessoa: a descrição do emissor, senão o código.
    pub(crate) fn reason(&self) -> String {
        if let Some(reason) = &self.display_reason {
            return reason.clone();
        }
        match &self.error_description {
            Some(description) if !description.is_empty() => {
                format!("{description} ({})", self.error)
            }
            _ => self.error.clone(),
        }
    }

    /// Se o emissor recusou o próprio cliente (o client id), e não a pessoa ou o pedido.
    pub(crate) fn refuses_client(&self) -> bool {
        refuses_client(&self.error)
    }
}

/// Se o código OAuth diz que o emissor recusou o cliente; os dois últimos são do GitHub.
pub fn refuses_client(error: &str) -> bool {
    matches!(
        error,
        "invalid_client"
            | "unauthorized_client"
            | "incorrect_client_credentials"
            | "device_flow_disabled"
    )
}

/// Os tokens que um emissor devolve.
#[derive(Deserialize)]
pub struct TokenResponse {
    pub(crate) access_token: String,
    #[serde(default)]
    pub(crate) refresh_token: Option<String>,
    #[serde(default)]
    pub(crate) id_token: Option<String>,
    #[serde(default)]
    pub(crate) expires_in: Option<u64>,
}

impl TokenResponse {
    /// Quando o access token expira: pelo `expires_in`, senão pela claim `exp` do JWT.
    pub(crate) fn expires_at(&self) -> Option<Timestamp> {
        if let Some(seconds) = self.expires_in {
            let millis = i64::try_from(seconds.saturating_mul(1000)).unwrap_or(i64::MAX);
            return Some(Timestamp::from_millis(
                SystemClock.now().as_millis().saturating_add(millis),
            ));
        }
        let exp = claims(&self.access_token)?.get("exp")?.as_i64()?;
        Some(Timestamp::from_millis(exp.saturating_mul(1000)))
    }
}

/// Manda um formulário ao emissor e lê a resposta.
pub async fn post_form(
    client: &crate::http::Client,
    url: &str,
    headers: &HeaderMap,
    fields: &[(&str, &str)],
) -> Result<Answer, crate::http::RequestError> {
    let body = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(fields)
        .finish();
    let response = client
        .post(url)?
        .headers(headers.clone())
        .header(CONTENT_TYPE, "application/x-www-form-urlencoded")
        .body(body)
        .send()
        .await?;
    let status = response.status().as_u16();
    let body = response.text().await?;
    let error = serde_json::from_str::<OAuthError>(&body);
    // O GitHub manda os erros OAuth com status 200: um corpo de sucesso com `error` é erro.
    if (200..300).contains(&status) && error.is_err() {
        return Ok(Answer::Success(body));
    }
    Ok(match error {
        Ok(mut error) => {
            error.status = Some(status);
            error.display_reason = Some(redact_form_secrets(error.reason(), fields));
            error.error_description = None;
            Answer::Error(error)
        }
        Err(_) => Answer::Other {
            status,
            body: redact_form_secrets(body, fields),
        },
    })
}

/// Oculta credenciais que um emissor ou proxy repetir no diagnóstico do formulário.
fn redact_form_secrets(mut message: String, fields: &[(&str, &str)]) -> String {
    for &(name, value) in fields {
        if !value.is_empty()
            && matches!(
                name,
                "code" | "code_verifier" | "device_code" | "refresh_token"
            )
        {
            message = message.replace(value, "[redacted]");
        }
    }
    message
}

/// As claims de um JWT, sem conferir a assinatura: o Trama só lê a conta e a expiração do token
/// que o próprio emissor acabou de mandar.
pub fn claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?;
    serde_json::from_slice(&bytes).ok()
}
