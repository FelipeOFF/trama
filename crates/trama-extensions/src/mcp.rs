//! Os servidores MCP declarados (I25 e I27 do grill do M4b).
//!
//! Uma declaração diz o transporte e o endereço do servidor, no formato do `mcpServers` do Claude
//! Code, que o `mcp.servers` das settings do Trama também usa. Um servidor `stdio` sobe o
//! `command` com os `args` e o `env`; um `http` (ou `streamable-http`, o outro nome do Claude Code)
//! fala Streamable HTTP com o `url`, mandando os `headers` em cada request. Sem `type`, o `command`
//! diz que é stdio, e o `url`, que é http. Um servidor SSE, WebSocket ou de outro transporte fica
//! de fora, com um aviso.

use std::collections::BTreeMap;
use std::fmt;

use serde_json::{Map, Value};

/// Como o Trama fala com um servidor declarado.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpEndpoint {
    /// Um processo local que fala MCP pelo stdin e pelo stdout.
    Stdio {
        command: String,
        args: Vec<String>,
        env: BTreeMap<String, String>,
    },
    /// Um servidor remoto que fala Streamable HTTP.
    Http {
        url: String,
        headers: BTreeMap<String, String>,
    },
}

/// Por que uma declaração não dá um servidor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum McpRefusal {
    /// A declaração está errada.
    Invalid(String),
    /// A declaração vale, mas o Trama não fala o transporte dela, e o servidor fica de fora.
    Unsupported(String),
}

impl fmt::Display for McpRefusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) | Self::Unsupported(message) => formatter.write_str(message),
        }
    }
}

impl McpEndpoint {
    /// O transporte e o endereço da declaração de um servidor.
    pub fn parse(declaration: &Value) -> Result<Self, McpRefusal> {
        let Value::Object(fields) = declaration else {
            return Err(invalid("a declaração do servidor precisa ser um objeto"));
        };
        let kind = match fields.get("type") {
            None | Some(Value::Null) => None,
            Some(Value::String(kind)) => Some(kind.as_str()),
            Some(_) => return Err(invalid("o `type` precisa ser um texto")),
        };
        match kind {
            Some("stdio") => stdio(fields),
            Some("http" | "streamable-http") => http(fields),
            Some("sse") => Err(McpRefusal::Unsupported(
                "o transporte SSE, que o MCP deixou de usar, não é falado pelo Trama; use `http`"
                    .to_owned(),
            )),
            Some("ws") => Err(McpRefusal::Unsupported(
                "o transporte WebSocket não é falado pelo Trama".to_owned(),
            )),
            Some(other) => Err(McpRefusal::Unsupported(format!(
                "o transporte `{other}` não é falado pelo Trama"
            ))),
            None if present(fields, "command") => stdio(fields),
            None if present(fields, "url") => http(fields),
            None => Err(invalid(
                "falta o `command` de um servidor stdio ou o `url` de um servidor http",
            )),
        }
    }
}

fn stdio(fields: &Map<String, Value>) -> Result<McpEndpoint, McpRefusal> {
    Ok(McpEndpoint::Stdio {
        command: required(fields, "command", "o executável do servidor")?,
        args: strings(fields, "args")?,
        env: texts(fields, "env")?,
    })
}

fn http(fields: &Map<String, Value>) -> Result<McpEndpoint, McpRefusal> {
    Ok(McpEndpoint::Http {
        url: required(fields, "url", "o endereço do servidor")?,
        headers: texts(fields, "headers")?,
    })
}

fn invalid(message: &str) -> McpRefusal {
    McpRefusal::Invalid(message.to_owned())
}

fn present(fields: &Map<String, Value>, key: &str) -> bool {
    fields.get(key).is_some_and(|value| !value.is_null())
}

/// O texto não vazio da chave.
fn required(fields: &Map<String, Value>, key: &str, what: &str) -> Result<String, McpRefusal> {
    match fields.get(key) {
        Some(Value::String(text)) if !text.trim().is_empty() => Ok(text.clone()),
        _ => Err(McpRefusal::Invalid(format!(
            "o `{key}` precisa dizer {what}"
        ))),
    }
}

/// A lista de textos da chave, vazia sem ela.
fn strings(fields: &Map<String, Value>, key: &str) -> Result<Vec<String>, McpRefusal> {
    match fields.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_owned))
            .collect::<Option<_>>()
            .ok_or_else(|| {
                McpRefusal::Invalid(format!("o `{key}` precisa ser uma lista de textos"))
            }),
        Some(_) => Err(McpRefusal::Invalid(format!(
            "o `{key}` precisa ser uma lista de textos"
        ))),
    }
}

/// O mapa de nome para texto da chave, vazio sem ela; um nome com `null` fica de fora.
fn texts(fields: &Map<String, Value>, key: &str) -> Result<BTreeMap<String, String>, McpRefusal> {
    let refusal = || McpRefusal::Invalid(format!("o `{key}` precisa ser um objeto de textos"));
    match fields.get(key) {
        None | Some(Value::Null) => Ok(BTreeMap::new()),
        Some(Value::Object(entries)) => entries
            .iter()
            .filter(|(_, value)| !value.is_null())
            .map(|(name, value)| {
                value
                    .as_str()
                    .map(|text| (name.clone(), text.to_owned()))
                    .ok_or_else(refusal)
            })
            .collect(),
        Some(_) => Err(refusal()),
    }
}

#[cfg(test)]
#[path = "mcp_tests.rs"]
mod tests;
