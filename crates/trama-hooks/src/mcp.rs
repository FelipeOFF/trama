//! O hook `mcp_tool` (I03, I35 do grill do M4b; `docs/research/m4b-claude-code-hooks.md` §3.5).
//!
//! O hook chama a tool `tool` do servidor `server` pela interface de MCP que o runtime dá à
//! sessão, com o `input` como argumentos. Cada `${caminho}` nos textos do `input` vira o valor
//! desse caminho na entrada do hook, como `${tool_input.file_path}`, como no Claude Code: um
//! texto entra como está, um objeto ou uma lista entram em JSON, um número ou um booleano entram
//! escritos, e um caminho que não existe, ou que dá `null`, vira vazio. Um número no caminho
//! escolhe o item de uma lista.
//!
//! O texto da resposta vale como o stdout de um `command` com exit 0. Uma resposta com `isError`,
//! um servidor indisponível, o MCP desligado e uma sessão sem MCP são falhas do hook.

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use regex::{Captures, Regex};
use serde_json::{Map, Value};
use tokio_util::sync::CancellationToken;

use crate::hook::McpTool;
use crate::outcome::Reply;

/// Um `${caminho}` num texto do `input`.
static PATH: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_.]*)\}").ok());

/// A chamada de um hook `mcp_tool`, com os `${caminho}` dos argumentos já trocados.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpRequest {
    /// O servidor, pelo nome que o hook dá.
    pub server: String,
    /// A tool, pelo nome no servidor.
    pub tool: String,
    pub arguments: Map<String, Value>,
}

/// O que a tool respondeu: o texto dos blocos, um por linha, e se ela disse que deu erro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpAnswer {
    pub text: String,
    pub is_error: bool,
}

/// A resposta da tool, ou o motivo, para a pessoa, de a chamada não ter acontecido.
pub type McpReply = Pin<Box<dyn Future<Output = Result<McpAnswer, String>> + Send>>;

/// Quem chama as tools MCP dos hooks `mcp_tool` de uma sessão: o runtime, com os servidores da
/// thread.
pub type McpSource = Arc<dyn Fn(McpRequest) -> McpReply + Send + Sync>;

/// O motivo da falha de um hook `mcp_tool` numa sessão sem MCP.
const NO_MCP: &str = "nenhum servidor MCP está ao alcance deste hook";

/// Chama a tool do hook com a entrada `input`, até o prazo vencer ou o evento ser cancelado.
pub async fn run(
    call: &McpTool,
    source: Option<&McpSource>,
    input: &Value,
    limit: Option<Duration>,
    cancel: &CancellationToken,
) -> Reply {
    let Some(source) = source else {
        return Reply::Failed(NO_MCP.to_owned());
    };
    let request = McpRequest {
        server: call.server.clone(),
        tool: call.tool.clone(),
        arguments: call
            .input
            .iter()
            .map(|(key, value)| (key.clone(), interpolated(value, input)))
            .collect(),
    };
    let deadline = async {
        match limit {
            Some(limit) => tokio::time::sleep(limit).await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        answer = source(request) => reply(answer),
        () = deadline => Reply::TimedOut(format!(
            "passou de {} s e foi cancelado",
            limit.unwrap_or_default().as_secs_f64()
        )),
        () = cancel.cancelled() => Reply::Interrupted,
    }
}

/// A resposta da tool como a de um `command`: o texto é o stdout do exit 0, e o erro é uma falha.
fn reply(answer: Result<McpAnswer, String>) -> Reply {
    match answer {
        Ok(McpAnswer {
            text,
            is_error: false,
        }) => Reply::Exited {
            code: 0,
            stdout: text,
            stderr: String::new(),
        },
        Ok(McpAnswer { text, .. }) => Reply::Failed(match text.trim() {
            "" => "a tool MCP respondeu com erro".to_owned(),
            text => format!("a tool MCP respondeu com erro: {text}"),
        }),
        Err(reason) => Reply::Failed(reason),
    }
}

/// O valor com cada `${caminho}` dos textos trocado pelo valor dele na entrada.
fn interpolated(value: &Value, input: &Value) -> Value {
    match value {
        Value::String(text) => Value::String(substituted(text, input)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|item| interpolated(item, input)).collect())
        }
        Value::Object(members) => Value::Object(
            members
                .iter()
                .map(|(key, member)| (key.clone(), interpolated(member, input)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn substituted(text: &str, input: &Value) -> String {
    let Some(path) = PATH.as_ref() else {
        return text.to_owned();
    };
    path.replace_all(text, |captures: &Captures<'_>| {
        let path = captures.get(1).map_or("", |path| path.as_str());
        match at(input, path) {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(text)) => text.clone(),
            Some(other) => other.to_string(),
        }
    })
    .into_owned()
}

/// O valor no caminho, com os nomes separados por `.`.
fn at<'a>(input: &'a Value, path: &str) -> Option<&'a Value> {
    path.split('.').try_fold(input, |value, key| match value {
        Value::Object(members) => members.get(key),
        Value::Array(items) => key.parse::<usize>().ok().and_then(|index| items.get(index)),
        _ => None,
    })
}
