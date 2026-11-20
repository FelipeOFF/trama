//! Os resources dos servidores MCP (I32, I39, I45): o que a pessoa anexa ao prompt com
//! `@servidor:protocolo://caminho` e as duas tools com que o modelo lista e lê os resources. As
//! tools não entram no request: a busca as acha junto das tools dos servidores, e
//! `invoke_mcp_tool` as chama pelo nome.

use std::path::Path;
use std::sync::Arc;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use rmcp::model::{JsonObject, ReadResourceResult, Resource, ResourceContents};
use serde::Serialize;
use serde_json::{Value, json};

use crate::connection::{Connection, McpTool};
use crate::fence::{fenced, fenced_as};
use crate::render::{Invoked, write};
use crate::servers::{Servers, State, unknown_server};

/// O id da tool que lista os resources.
pub const LIST_RESOURCES: &str = "list_mcp_resources";
/// O id da tool que lê um resource.
pub const READ_RESOURCE: &str = "read_mcp_resource";

const LIST_DESCRIPTION: &str = "Lists the resources that the connected MCP servers offer, such \
as files, records or documents, with the URI that read_mcp_resource reads. Pass `server` to list \
only the resources of that server.";

const READ_DESCRIPTION: &str = "Reads a resource of an MCP server by its URI, as \
list_mcp_resources gives it. Text comes inside a fence; binary content is saved as a file of \
this thread.";

/// O que a listagem diz de cada resource.
#[derive(Serialize)]
struct Listed<'a> {
    server: &'a str,
    uri: String,
    name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(rename = "mimeType", skip_serializing_if = "Option::is_none")]
    mime_type: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    description: Option<String>,
}

impl<'a> Listed<'a> {
    fn of(server: &'a str, resource: Resource) -> Self {
        Self {
            server,
            uri: resource.uri,
            name: resource.name,
            title: resource.title,
            mime_type: resource.mime_type,
            description: resource.description,
        }
    }
}

/// As duas tools de resources, como a busca as mostra e a chamada confere os argumentos.
pub fn tools() -> [McpTool; 2] {
    let server = |description: &str| json!({"description": description, "type": "string"});
    [
        builtin(
            LIST_RESOURCES,
            LIST_DESCRIPTION,
            &json!({
                "additionalProperties": false,
                "properties": {"server": server("List only the resources of this MCP server.")},
                "type": "object",
            }),
        ),
        builtin(
            READ_RESOURCE,
            READ_DESCRIPTION,
            &json!({
                "additionalProperties": false,
                "properties": {
                    "server": server("The MCP server that offers the resource."),
                    "uri": {"description": "The URI of the resource.", "type": "string"},
                },
                "required": ["server", "uri"],
                "type": "object",
            }),
        ),
    ]
}

fn builtin(id: &str, description: &str, schema: &Value) -> McpTool {
    McpTool::new(
        id.to_owned(),
        id.to_owned(),
        description.to_owned(),
        Arc::new(schema.as_object().cloned().unwrap_or_default()),
    )
}

/// A tool de resources com este id, se é uma.
pub fn tool(id: &str) -> Option<McpTool> {
    tools().into_iter().find(|tool| tool.id == id)
}

/// Chama a tool de resources `tool` com os argumentos, que já seguem o schema dela. O que é
/// binário vira um arquivo em `files`.
pub async fn call(servers: &Servers, tool: &str, arguments: &JsonObject, files: &Path) -> Invoked {
    let text = |field: &str| arguments.get(field).and_then(Value::as_str);
    if tool == LIST_RESOURCES {
        return list(servers, text("server")).await;
    }
    let (server, uri) = (
        text("server").unwrap_or_default(),
        text("uri").unwrap_or_default(),
    );
    let connection = match connected(servers, server).await {
        Ok(connection) => connection,
        Err(error) => return Invoked::error(error),
    };
    let result = match connection.read_resource(uri).await {
        Ok(result) => result,
        Err(reason) => {
            return Invoked::error(format!(
                "MCP server {server} could not read the resource {uri}: {reason}"
            ));
        }
    };
    let files = files.to_path_buf();
    tokio::task::spawn_blocking(move || contents(result, Some(&files)))
        .await
        .unwrap_or_else(|_| Err("The MCP resource could not be read.".to_owned()))
        .map_or_else(Invoked::error, Invoked::ok)
}

/// O texto que anexa o resource `uri` do servidor `server` ao prompt, ou por que ele não pôde
/// ser lido. O que é binário fica de fora, com uma nota.
pub async fn attach(servers: &Servers, server: &str, uri: &str) -> Result<String, String> {
    let connection = connected(servers, server).await?;
    let body = contents(connection.read_resource(uri).await?, None)?;
    Ok(format!(
        "The person attached the MCP resource `{uri}` of server `{server}`. Its full contents \
         follow; do not read it again unless it may have changed.\n\n{body}"
    ))
}

/// Os resources de todos os servidores, ou só de `server`, depois de esperar os que conectam.
async fn list(servers: &Servers, server: Option<&str>) -> Invoked {
    let settled = servers.settled().await;
    if let Some(name) = server
        && !settled.iter().any(|(declared, _)| declared == name)
    {
        return Invoked::error(unknown_server(name, &settled));
    }
    let mut listed = Vec::new();
    let mut notes = Vec::new();
    for (name, state) in &settled {
        if server.is_some_and(|wanted| wanted != name) {
            continue;
        }
        let found = match state {
            State::Ready(connection) if connection.resources => connection.list_resources().await,
            State::Failed(reason) => Err(reason.clone()),
            State::Ready(_) | State::Connecting => Ok(Vec::new()),
        };
        match found {
            Ok(resources) => listed.extend(
                resources
                    .into_iter()
                    .map(|resource| Listed::of(name, resource)),
            ),
            Err(reason) => notes.push(format!("Server `{name}` is unavailable: {reason}.")),
        }
    }
    let mut output = if listed.is_empty() {
        "No MCP resources are available.".to_owned()
    } else {
        let json = serde_json::to_string_pretty(&listed).unwrap_or_default();
        format!(
            "{}\n\nRead one with invoke_mcp_tool: the tool ID {READ_RESOURCE}, with its `server` \
             and `uri`.",
            fenced_as("json", &json)
        )
    };
    for note in notes {
        output.push_str("\n\n");
        output.push_str(&note);
    }
    Invoked::ok(output)
}

/// A conexão do servidor `name`, depois de ele terminar de conectar.
async fn connected(servers: &Servers, name: &str) -> Result<Arc<Connection>, String> {
    let Some(server) = servers.server(name) else {
        return Err(unknown_server(name, &servers.snapshot()));
    };
    match servers.settle(&server).await {
        State::Ready(connection) => Ok(connection),
        State::Failed(reason) => Err(format!("MCP server {name} is not connected: {reason}")),
        State::Connecting => Err(format!("MCP server {name} is still connecting.")),
    }
}

/// O conteúdo lido como o modelo o lê. Sem `files`, o binário fica de fora, com uma nota.
fn contents(result: ReadResourceResult, files: Option<&Path>) -> Result<String, String> {
    let sections = result
        .contents
        .into_iter()
        .map(|content| section(content, files))
        .collect::<Result<Vec<_>, _>>()?;
    if sections.is_empty() {
        return Ok("The resource has no contents.".to_owned());
    }
    Ok(sections.join("\n\n"))
}

fn section(content: ResourceContents, files: Option<&Path>) -> Result<String, String> {
    match content {
        ResourceContents::TextResourceContents {
            uri,
            mime_type,
            text,
            ..
        } => {
            let kind = mime_type.map_or_else(String::new, |mime| format!(" ({mime})"));
            Ok(format!("Contents of `{uri}`{kind}:\n\n{}", fenced(&text)))
        }
        ResourceContents::BlobResourceContents {
            uri,
            mime_type,
            blob,
            ..
        } => binary(&uri, mime_type.as_deref(), &blob, files),
        _ => Ok("[The resource has contents that were left out.]".to_owned()),
    }
}

/// O conteúdo binário gravado como um arquivo da thread em `files`, ou a nota de que ele ficou
/// de fora.
fn binary(
    uri: &str,
    mime: Option<&str>,
    blob: &str,
    files: Option<&Path>,
) -> Result<String, String> {
    let mime = mime.unwrap_or("application/octet-stream");
    let Some(files) = files else {
        return Ok(format!(
            "Contents of `{uri}` ({mime}): binary, left out. Read the resource with \
             {READ_RESOURCE} to get it as a file."
        ));
    };
    let bytes = STANDARD
        .decode(blob.trim())
        .map_err(|_| format!("The binary contents of {uri} are not valid base64."))?;
    let path = write(files, mime, &bytes, "bin")
        .map_err(|error| format!("The MCP resource {uri} was not saved: {error}."))?;
    Ok(format!(
        "Contents of `{uri}` ({mime}, {} bytes): saved as a file of this thread at `{}`. You \
         cannot see it, but you can pass the path to a tool or show it to the person.",
        bytes.len(),
        path.display()
    ))
}
