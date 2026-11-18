//! A classificação das falhas da OpenAI (F08): pelo `code`, depois pelo `type`, depois pelo
//! status HTTP, como na referência.

use serde::Deserialize;
use serde_json::Value;
use trama_core::FailureCategory;

use crate::stream;
use crate::{Failure, failure};

/// Um erro da API: no corpo de uma resposta de erro, num evento `error` ou numa resposta
/// `failed`. O `code` e o `type` podem faltar ou vir `null`.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct ApiError {
    #[serde(default)]
    pub(crate) message: Option<String>,
    #[serde(default, rename = "type")]
    pub(crate) kind: Option<Value>,
    #[serde(default)]
    pub(crate) code: Option<Value>,
}

impl ApiError {
    /// A categoria pelo `code`, senão pelo `type`; `None` quando nenhum dos dois é conhecido.
    fn category(&self) -> Option<FailureCategory> {
        let message = self.message.as_deref().unwrap_or_default();
        [&self.code, &self.kind]
            .into_iter()
            .filter_map(|value| value.as_ref()?.as_str())
            .find_map(|value| discriminator(value, message))
    }

    /// A falha de um erro que chegou no meio do stream, sem status: `Unknown` quando nem o
    /// `code` nem o `type` são conhecidos.
    pub(crate) fn into_failure(self) -> Failure {
        let category = self.category().unwrap_or(FailureCategory::Unknown);
        Failure::new(category, None, self.message.unwrap_or_default())
    }
}

/// O corpo de uma resposta de erro: `{"error": {"message", "type", "param", "code"}}`.
#[derive(Debug, Deserialize)]
struct ErrorBody {
    error: ApiError,
}

/// A falha de uma resposta com status de erro: pelo corpo, quando ele tem a forma de erro da API,
/// senão pelo status, com o corpo como mensagem. O corpo cortado é erro de rede.
pub(crate) async fn error_response(response: reqwest::Response) -> Failure {
    let status = response.status().as_u16();
    let retry_after = failure::retry_after(response.headers());
    let body = match response.text().await {
        Ok(body) => body,
        Err(error) => return stream::network(&error),
    };
    let mut failure = match serde_json::from_str::<ErrorBody>(&body) {
        Ok(ErrorBody { error }) => {
            let category = error
                .category()
                .unwrap_or_else(|| failure::from_http_status(status, &body));
            Failure::new(category, Some(status), error.message.unwrap_or(body))
        }
        Err(_) => Failure::new(failure::from_http_status(status, &body), Some(status), body),
    };
    failure.retry_after = retry_after;
    failure
}

/// A categoria de um `code` ou `type` da OpenAI, pela tabela da referência.
fn discriminator(value: &str, message: &str) -> Option<FailureCategory> {
    let category = match value {
        "request_too_large" | "context_length_exceeded" => FailureCategory::PromptTooLong {
            tokens: failure::prompt_too_long(message),
        },
        "invalid_encrypted_content" => FailureCategory::InvalidEncryptedContent,
        "authentication_error" => FailureCategory::Authentication,
        "permission_error" => FailureCategory::PermissionDenied,
        "cyber_policy" | "invalid_prompt" => FailureCategory::ContentPolicy,
        "not_found_error" => FailureCategory::NotFound,
        "billing_error"
        | "insufficient_quota"
        | "usage_limit_reached"
        | "payment_required_error"
        | "credit_balance_exhausted"
        | "project_spend_limit_exceeded"
        | "organization_spend_limit_exceeded"
        | "organization_usage_limit_exceeded" => FailureCategory::BillingOrQuota,
        "rate_limit_error" | "rate_limit_exceeded" => FailureCategory::RateLimited,
        "overloaded_error" | "slow_down" | "server_is_overloaded" => FailureCategory::Overloaded,
        "invalid_request_error" => FailureCategory::InvalidRequest,
        "conflict_error" => FailureCategory::Conflict,
        "timeout_error" | "request_timed_out" => FailureCategory::Timeout,
        "api_error" | "server_error" | "internal_server_error" => FailureCategory::ServerError,
        _ => return None,
    };
    Some(category)
}
