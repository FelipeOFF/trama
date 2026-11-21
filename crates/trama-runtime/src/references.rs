//! As referências do prompt (I39). No M4b, o `@` só anexa resources MCP:
//! `@servidor:protocolo://caminho`, no início de uma linha ou depois de um espaço, como no Claude
//! Code, com o servidor pelo nome conhecido mais longo antes do `:`. Cada resource citado de um
//! servidor declarado é lido antes de o prompt ser gravado e entra como um bloco de texto depois
//! dos da pessoa; um que não pôde ser lido recusa o prompt.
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

/// Os resources citados nos textos do prompt, na ordem em que aparecem e sem repetição, dos
/// servidores com os nomes em `servers`. O servidor de uma citação é o do nome mais longo que
/// começa o texto depois do `@` seguido de `:`, como no `/servidor:prompt` (#94), para o nome de
/// um servidor de plugin, `plugin:<plugin>:<servidor>`, valer inteiro.
pub fn mentions(content: &[ContentBlock], servers: &[&str]) -> Vec<Mention> {
    let mut found: Vec<Mention> = Vec::new();
    for token in content.iter().flat_map(tokens) {
        let Some(server) = mcp::longest_prefix(token, servers.iter().copied()) else {
            continue;
        };
        let uri = &token[server.len() + 1..];
        let mention = Mention {
            server: server.to_owned(),
            uri: uri.to_owned(),
        };
        if is_uri(uri) && !found.contains(&mention) {
            found.push(mention);
        }
    }
    found
}

/// Se o prompt pode citar um resource: um `@` seguido de um texto com `://`.
fn cites(content: &[ContentBlock]) -> bool {
    content
        .iter()
        .flat_map(tokens)
        .any(|token| token.contains("://"))
}

/// O texto depois de cada `@` de um bloco de texto, no início de uma linha ou depois de um espaço,
/// até o espaço seguinte e sem a pontuação do fim.
fn tokens(block: &ContentBlock) -> Vec<&str> {
    let ContentBlock::Text { text } = block else {
        return Vec::new();
    };
    text.match_indices('@')
        .filter(|(at, _)| {
            text[..*at]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace)
        })
        .map(|(at, _)| {
            let rest = &text[at + 1..];
            rest[..rest.find(char::is_whitespace).unwrap_or(rest.len())].trim_end_matches(TRAILING)
        })
        .collect()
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
    if !cites(content) {
        return Ok(None);
    }
    let settings = McpSettings::read(&inner.live_settings(workspace_root.as_deref())?)?;
    let expansion = mcp::Expansion::of(inner, Some(checkout_root)).await;
    let list = settings
        .resolve(&expansion, inner.home.as_deref(), Some(checkout_root))
        .await;
    let cited = if list.enabled {
        mentions(content, &list.names())
    } else {
        Vec::new()
    };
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
