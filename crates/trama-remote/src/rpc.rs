//! A leitura de uma linha da entrada como mensagem JSON-RPC e os erros do protocolo.

use serde::de::DeserializeOwned;
use serde_json::Value;
use trama_remote_protocol::{Error, JSONRPC, Response, code};

/// O que uma linha da entrada é.
#[derive(Debug)]
pub enum Incoming {
    /// Um pedido, que espera resposta.
    Request {
        id: Value,
        method: String,
        params: Value,
    },
    /// Uma notificação, sem resposta.
    Notification { method: String, params: Value },
}

/// A mensagem da linha, ou a resposta de erro de uma linha que não é um pedido.
pub fn parse(line: &str) -> Result<Incoming, Box<Response>> {
    let value: Value = serde_json::from_str(line).map_err(|error| {
        Box::new(Response::error(
            Value::Null,
            Error::new(code::PARSE_ERROR, format!("a linha não é JSON: {error}")),
        ))
    })?;
    let Value::Object(mut object) = value else {
        return Err(Box::new(invalid(
            Value::Null,
            "a mensagem precisa ser um objeto JSON",
        )));
    };
    let id = object.remove("id");
    let reply_id = id.clone().unwrap_or(Value::Null);
    if object.get("jsonrpc").and_then(Value::as_str) != Some(JSONRPC) {
        return Err(Box::new(invalid(
            reply_id,
            "o campo `jsonrpc` precisa ser \"2.0\"",
        )));
    }
    let Some(Value::String(method)) = object.remove("method") else {
        return Err(Box::new(invalid(reply_id, "falta o `method` do pedido")));
    };
    let params = object.remove("params").unwrap_or(Value::Null);
    Ok(match id {
        Some(id) => Incoming::Request { id, method, params },
        None => Incoming::Notification { method, params },
    })
}

fn invalid(id: Value, message: &str) -> Response {
    Response::error(id, Error::new(code::INVALID_REQUEST, message))
}

/// Os parâmetros no formato do método, ou o erro que diz o que veio errado.
pub fn params<T: DeserializeOwned>(method: &str, params: Value) -> Result<T, Error> {
    serde_json::from_value(params).map_err(|error| {
        Error::new(
            code::INVALID_PARAMS,
            format!("os parâmetros de `{method}` não se leem: {error}"),
        )
    })
}

/// O erro de quem chama com parâmetros que o cliente recusa.
pub fn invalid_params(message: impl Into<String>) -> Error {
    Error::new(code::INVALID_PARAMS, message)
}

/// O erro de um pedido que o cliente não conseguiu atender.
pub fn internal(message: impl Into<String>) -> Error {
    Error::new(code::INTERNAL_ERROR, message)
}
