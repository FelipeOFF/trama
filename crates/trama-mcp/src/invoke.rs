//! A chamada de uma tool MCP pelo id que a busca deu (I26, I33): os argumentos são conferidos
//! contra o schema antes, e a chamada espera o servidor da tool, se ele ainda conecta, até o prazo
//! de conexão. Os ids das tools de resources chamam as do Trama (I45).

use std::path::Path;
use std::sync::Arc;

use serde_json::Value;

use crate::connection::{CallError, Connection, seconds};
use crate::render::{Invoked, render};
use crate::servers::{Server, Servers, State};
use crate::{resources, tool_id};

/// Chama a tool `tool_id` com os argumentos, gravando as imagens do resultado, e os resources
/// binários, em `images`.
pub async fn invoke(servers: &Servers, tool_id: &str, arguments: Value, images: &Path) -> Invoked {
    let arguments = match arguments {
        Value::Null => serde_json::Map::new(),
        Value::Object(arguments) => arguments,
        _ => {
            return Invoked::error(
                "MCP tools require structured JSON input: `arguments` must be a JSON object.",
            );
        }
    };
    if let Some(builtin) = resources::tool(tool_id) {
        if let Err(error) = builtin.check(&Value::Object(arguments.clone())) {
            return Invoked::error(error);
        }
        return resources::call(servers, tool_id, &arguments, images).await;
    }
    let (server, connection) = match connection(servers, tool_id).await {
        Ok(found) => found,
        Err(error) => return Invoked::error(error),
    };
    let Some(tool) = connection.tools.iter().find(|tool| tool.id == tool_id) else {
        return Invoked::error(unknown(tool_id));
    };
    if let Err(error) = tool.check(&Value::Object(arguments.clone())) {
        return Invoked::error(error);
    }
    let name = &server.config.name;
    let timeouts = servers.timeouts();
    let idle = timeouts.idle(&server.config.transport);
    match connection.call(tool, arguments, idle).await {
        Ok(result) => {
            let images = images.to_path_buf();
            tokio::task::spawn_blocking(move || render(result, &images))
                .await
                .unwrap_or_else(|_| Invoked::error("The MCP result could not be read."))
        }
        Err(CallError::Closed) => {
            servers.notice_loss(&server);
            Invoked::error(format!(
                "MCP server {name} closed the connection during the call to {tool_id}; it \
                 reconnects for the next call."
            ))
        }
        Err(CallError::Idle(waited)) => Invoked::error(format!(
            "MCP tool {tool_id} timed out: the server sent no response nor progress for {}.",
            seconds(waited)
        )),
        Err(CallError::Rejected(reason)) => Invoked::error(format!(
            "MCP server {name} rejected the call to {tool_id}: {reason}"
        )),
    }
}

/// O servidor do id e a conexão dele, depois de ele terminar de conectar.
async fn connection(
    servers: &Servers,
    tool_id: &str,
) -> Result<(Arc<Server>, Arc<Connection>), String> {
    let server = servers
        .snapshot()
        .into_iter()
        .map(|(name, _)| name)
        .find(|name| {
            tool_id::part(name).is_some_and(|part| {
                tool_id
                    .strip_prefix(&part)
                    .is_some_and(|rest| rest.starts_with("__"))
            })
        })
        .and_then(|name| servers.server(&name))
        .ok_or_else(|| unknown(tool_id))?;
    match servers.settle(&server).await {
        State::Ready(connection) => Ok((server, connection)),
        State::Failed(reason) => Err(format!(
            "MCP server {} is not connected: {reason}",
            server.config.name
        )),
        State::Connecting => Err(format!(
            "MCP server {} is still connecting; call the tool again in a moment.",
            server.config.name
        )),
    }
}

fn unknown(tool_id: &str) -> String {
    format!("Unknown tool ID {tool_id}. Use search_mcp_tools to find an available tool.")
}
