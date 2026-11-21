//! A chamada de uma tool MCP por um hook `mcp_tool` (I03): pelo nome do servidor e da tool, sem o
//! id da busca e sem conferir o schema, com a resposta em texto, como o Claude Code a dá ao hook.
//! Os motivos de uma chamada que não aconteceu são para a pessoa, nos avisos do hook.

use rmcp::model::{CallToolResult, ContentBlock, JsonObject};

use crate::connection::{CallError, seconds};
use crate::servers::{Servers, State};

/// O que a tool respondeu.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Called {
    /// O texto de cada bloco, um por linha; um bloco que não é texto vira o tipo dele entre
    /// colchetes, como `[image]`.
    pub text: String,
    /// Se a tool disse que deu erro (`isError`).
    pub is_error: bool,
}

/// Chama a tool `tool` do servidor `server`, esperando o servidor se ele ainda conecta.
pub async fn call(
    servers: &Servers,
    server: &str,
    tool: &str,
    arguments: JsonObject,
) -> Result<Called, String> {
    let entry = servers
        .server(server)
        .ok_or_else(|| format!("o servidor MCP `{server}` não está declarado"))?;
    let connection = match servers.settle(&entry).await {
        State::Ready(connection) => connection,
        State::Failed(reason) => {
            return Err(format!(
                "o servidor MCP `{server}` não está conectado: {reason}"
            ));
        }
        State::Connecting => return Err(format!("o servidor MCP `{server}` não está conectado")),
    };
    let found = connection
        .tools
        .iter()
        .find(|listed| listed.name == tool)
        .ok_or_else(|| format!("o servidor MCP `{server}` não tem a tool `{tool}`"))?;
    let idle = servers.timeouts().idle(&entry.config.transport);
    match connection.call(found, arguments, idle).await {
        Ok(result) => Ok(Called {
            is_error: result.is_error.unwrap_or(false),
            text: text(&result),
        }),
        Err(CallError::Closed) => {
            servers.notice_loss(&entry);
            Err(format!(
                "o servidor MCP `{server}` fechou a conexão durante a chamada"
            ))
        }
        Err(CallError::Idle(waited)) => Err(format!(
            "a tool `{tool}` do servidor MCP `{server}` passou {} sem responder nem mandar \
             progresso",
            seconds(waited)
        )),
        Err(CallError::Rejected(reason)) => Err(format!(
            "o servidor MCP `{server}` recusou a chamada: {reason}"
        )),
    }
}

/// O texto dos blocos do resultado, um por linha.
fn text(result: &CallToolResult) -> String {
    result
        .content
        .iter()
        .map(|block| match block {
            ContentBlock::Text(text) => text.text.clone(),
            ContentBlock::Image(_) => "[image]".to_owned(),
            ContentBlock::Audio(_) => "[audio]".to_owned(),
            ContentBlock::Resource(_) => "[resource]".to_owned(),
            ContentBlock::ResourceLink(_) => "[resource_link]".to_owned(),
            _ => "[content]".to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n")
}
