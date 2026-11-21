//! Os prompts dos servidores MCP (I36): a pessoa invoca um com `/servidor:prompt args`, e as
//! mensagens dele entram no prompt dela. No protocolo, quem controla os prompts é a pessoa, então
//! eles não vão ao modelo nem como tools nem na listagem das skills.
//!
//! Os motivos de um prompt que não pôde ser lido são para a pessoa.

use std::collections::BTreeMap;
use std::path::Path;

use rmcp::model::Prompt;

use crate::render;
use crate::servers::{Servers, connected};

/// Um prompt de um servidor, como ele o lista.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct McpPrompt {
    pub name: String,
    pub description: Option<String>,
    /// Os argumentos, na ordem em que o servidor os lista.
    pub arguments: Vec<PromptArgument>,
}

/// Um argumento de um prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PromptArgument {
    pub name: String,
    pub description: Option<String>,
    pub required: bool,
}

impl From<Prompt> for McpPrompt {
    fn from(prompt: Prompt) -> Self {
        Self {
            name: prompt.name,
            description: prompt.description,
            arguments: prompt
                .arguments
                .unwrap_or_default()
                .into_iter()
                .map(|argument| PromptArgument {
                    name: argument.name,
                    description: argument.description,
                    required: argument.required.unwrap_or(false),
                })
                .collect(),
        }
    }
}

/// O prompt `name` do servidor `server`, depois de ele terminar de conectar; `None` quando o
/// servidor não tem prompts ou não tem esse.
pub async fn prompt(
    servers: &Servers,
    server: &str,
    name: &str,
) -> Result<Option<McpPrompt>, String> {
    let (_, connection) = connected(servers, server).await?;
    if !connection.prompts {
        return Ok(None);
    }
    let listed = connection
        .list_prompts()
        .await
        .map_err(|reason| format!("o servidor MCP `{server}` não listou os prompts: {reason}"))?;
    Ok(listed
        .into_iter()
        .find(|prompt| prompt.name == name)
        .map(McpPrompt::from))
}

/// As mensagens do prompt `name` do servidor `server` com os `arguments` nos campos dele, como o
/// modelo as lê, com as imagens gravadas em `images`.
pub async fn get_prompt(
    servers: &Servers,
    server: &str,
    name: &str,
    arguments: &BTreeMap<String, String>,
    images: &Path,
) -> Result<String, String> {
    let (_, connection) = connected(servers, server).await?;
    let result = connection
        .get_prompt(name, arguments)
        .await
        .map_err(|reason| {
            format!("o servidor MCP `{server}` recusou o prompt `{name}`: {reason}")
        })?;
    let images = images.to_path_buf();
    tokio::task::spawn_blocking(move || render::prompt_messages(result.messages, &images))
        .await
        .unwrap_or_else(|_| {
            Err(format!(
                "o prompt `{name}` do servidor MCP `{server}` não pôde ser lido"
            ))
        })
}
