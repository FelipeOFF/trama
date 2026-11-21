//! As referências do prompt (I39). No M4b, o `@` só anexa resources MCP:
//! `@servidor:protocolo://caminho`, no início de uma linha ou depois de um espaço, como no Claude
//! Code. Cada resource citado de um servidor declarado é lido antes de o prompt ser gravado e
//! entra como um bloco de texto depois dos da pessoa; um que não pôde ser lido recusa o prompt.
//! Qualquer outro `@` segue literal: os arquivos e os ambientes ficam para o M6 (#72).

use std::path::PathBuf;
use std::sync::Arc;

use trama_core::{ContentBlock, ThreadId};
use trama_mcp::Servers;

use crate::RuntimeError;
use crate::mcp::{self, McpSettings};
use crate::runtime::Inner;

/// A pontuação que encerra uma frase e não faz parte do URI citado, como a vírgula em
/// `@srv:file:///a.md, e`.
const TRAILING: [char; 11] = ['.', ',', ';', ':', '!', '?', ')', ']', '}', '"', '\''];

/// Um resource citado no prompt.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mention {
    pub server: String,
    pub uri: String,
}

/// Os resources citados nos textos do prompt, na ordem em que aparecem e sem repetição.
pub fn mentions(content: &[ContentBlock]) -> Vec<Mention> {
    let mut found: Vec<Mention> = Vec::new();
    for block in content {
        let ContentBlock::Text { text } = block else {
            continue;
        };
        for mention in in_text(text) {
            if !found.contains(&mention) {
                found.push(mention);
            }
        }
    }
    found
}

fn in_text(text: &str) -> impl Iterator<Item = Mention> + '_ {
    text.match_indices('@').filter_map(|(at, _)| {
        if text[..at]
            .chars()
            .next_back()
            .is_some_and(|before| !before.is_whitespace())
        {
            return None;
        }
        let rest = &text[at + 1..];
        let token = &rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())];
        let (server, uri) = token.trim_end_matches(TRAILING).split_once(':')?;
        (!server.is_empty() && is_uri(uri)).then(|| Mention {
            server: server.to_owned(),
            uri: uri.to_owned(),
        })
    })
}

/// Se o texto é um URI com protocolo e `//`: um esquema que começa com letra e segue com letras,
/// números, `+`, `-` ou `.`.
fn is_uri(text: &str) -> bool {
    let Some((scheme, _)) = text.split_once("://") else {
        return false;
    };
    let mut characters = scheme.chars();
    characters
        .next()
        .is_some_and(|first| first.is_ascii_alphabetic())
        && characters.all(|character| {
            character.is_ascii_alphanumeric() || matches!(character, '+' | '-' | '.')
        })
}

/// O prompt com os resources citados anexados: os blocos que a pessoa escreveu, seguidos de um
/// por resource.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub content: Vec<ContentBlock>,
    /// Quantos blocos do começo de `content` a pessoa escreveu.
    written: usize,
}

impl Attached {
    /// O prompt sem resources anexados.
    pub const fn plain(content: Vec<ContentBlock>) -> Self {
        let written = content.len();
        Self { content, written }
    }

    /// Os blocos que a pessoa escreveu, sem os resources anexados (I24).
    pub fn written(&self) -> &[ContentBlock] {
        &self.content[..self.written]
    }
}

/// O prompt com os resources citados anexados, lidos dos servidores MCP da thread, ou, numa
/// thread que ainda vai nascer, de servidores novos, devolvidos para ela. Os servidores só sobem
/// quando o prompt cita um servidor declarado.
pub async fn attached(
    inner: &Inner,
    thread: Option<ThreadId>,
    places: &(PathBuf, Option<PathBuf>),
    content: Vec<ContentBlock>,
) -> Result<(Attached, Option<Arc<Servers>>), RuntimeError> {
    let mut prompt = Attached::plain(content);
    let servers = Box::pin(attach(inner, thread, places, &mut prompt.content)).await?;
    Ok((prompt, servers))
}

async fn attach(
    inner: &Inner,
    thread: Option<ThreadId>,
    (checkout_root, workspace_root): &(PathBuf, Option<PathBuf>),
    content: &mut Vec<ContentBlock>,
) -> Result<Option<Arc<Servers>>, RuntimeError> {
    let mut cited = mentions(content);
    if cited.is_empty() {
        return Ok(None);
    }
    let settings = McpSettings::read(&inner.live_settings(workspace_root.as_deref())?)?;
    let expansion = mcp::Expansion::of(inner, Some(checkout_root)).await;
    let list = settings
        .resolve(&expansion, inner.home.as_deref(), Some(checkout_root))
        .await;
    cited.retain(|mention| list.enabled && list.named(&mention.server).is_some());
    let Some(servers) = (!cited.is_empty())
        .then(|| mcp::prompt_servers(inner, thread, checkout_root, (&list, settings.timeouts)))
        .flatten()
    else {
        return Ok(None);
    };
    for Mention { server, uri } in cited {
        let connected = list
            .named(&server)
            .map_or(server.as_str(), |found| &found.name);
        match trama_mcp::attach(&servers, connected, &uri).await {
            Ok(text) => content.push(ContentBlock::Text { text }),
            Err(reason) => {
                return Err(RuntimeError::ResourceRefused {
                    server,
                    uri,
                    reason,
                });
            }
        }
    }
    Ok(Some(servers))
}

#[cfg(test)]
#[path = "references_tests.rs"]
mod tests;
