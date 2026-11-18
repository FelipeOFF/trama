//! O request HTTP ao System One e a validação da resposta, para qualquer transporte.

use indexmap::IndexMap;
use serde::Serialize;
use serde_json::Value;

use crate::js;
use crate::{JevError, JevResponse};

/// O endpoint do System One da `TypeSafe`.
pub const SYSTEM_ONE_URL: &str = "https://api.typesafe.ai/v1/systemone";
/// O modelo padrão do Jev.
pub const DEFAULT_MODEL: &str = "jev-latest";
/// Quanto do corpo de uma resposta recusada entra no erro, em unidades UTF-16.
const ERROR_BODY_CHARS: f64 = 200.0;

/// Para onde e com que chave o request vai.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RequestParams<'a> {
    pub api_key: &'a str,
    /// Sem ele, [`DEFAULT_MODEL`].
    pub model: Option<&'a str>,
    /// Sem ela, [`SYSTEM_ONE_URL`].
    pub base_url: Option<&'a str>,
}

/// Um request ao Jev, pronto para qualquer cliente HTTP.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct JevRequest {
    pub url: String,
    pub method: &'static str,
    pub headers: IndexMap<&'static str, String>,
    pub body: String,
}

/// O request de uma chamada ao Jev.
///
/// É um `POST` com a chave no `Bearer` e o corpo com o modelo, o estado e as perguntas. O
/// estado pode ser qualquer JSON; a compactação manda o
/// [`CompactionState`](crate::CompactionState).
pub fn build_request(params: &RequestParams<'_>, state: &Value, questions: &Value) -> JevRequest {
    let headers = IndexMap::from([
        ("authorization", format!("Bearer {}", params.api_key)),
        ("content-type", "application/json".to_owned()),
    ]);
    let body = format!(
        "{{\"model\":{},\"state\":{},\"questions\":{}}}",
        js::quote(params.model.unwrap_or(DEFAULT_MODEL)),
        js::stringify(state),
        js::stringify(questions)
    );
    JevRequest {
        url: params.base_url.unwrap_or(SYSTEM_ONE_URL).to_owned(),
        method: "POST",
        headers,
        body,
    }
}

/// Valida o corpo de uma resposta: falha em qualquer coisa que não seja um objeto com
/// `answers`.
pub fn parse_response(status: u16, ok: bool, text: &str) -> Result<JevResponse, JevError> {
    if !ok {
        return Err(JevError::Status {
            status,
            body: js::head(text, ERROR_BODY_CHARS),
        });
    }
    let parsed: Value = serde_json::from_str(text).map_err(|_| JevError::MalformedJson)?;
    match parsed {
        Value::Object(body)
            if body
                .get("answers")
                .is_some_and(|answers| answers.is_object() || answers.is_array()) =>
        {
            Ok(JevResponse::from_body(body))
        }
        _ => Err(JevError::MissingAnswers),
    }
}

/// O elemento de `answers` chamado `name`; numa lista, só um índice canônico nomeia elemento.
fn lookup<'a>(answers: &'a Value, name: &str) -> Option<&'a Value> {
    match answers {
        Value::Object(map) => map.get(name),
        Value::Array(items) => name
            .parse::<usize>()
            .ok()
            .filter(|index| index.to_string() == name)
            .and_then(|index| items.get(index)),
        _ => None,
    }
}

/// A probabilidade `noul` da resposta `name`; falha quando ela não está lá.
pub fn noul_answer(answers: &Value, name: &str) -> Result<f64, JevError> {
    lookup(answers, name)
        .and_then(|answer| answer.as_object()?.get("noul")?.as_f64())
        .filter(|noul| noul.is_finite())
        .ok_or_else(|| JevError::InvalidAnswer {
            name: name.to_owned(),
        })
}
