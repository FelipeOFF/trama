//! A busca de tools MCP (I26): até 20 resultados em Markdown, agrupados por servidor, com o schema
//! completo só nos primeiros, como na referência. A busca espera os servidores que ainda
//! conectam, até o prazo de conexão, e diz quais ainda conectavam e quais ficaram indisponíveis.
//! Quando um dos servidores buscados oferece resources, as duas tools de resources entram na
//! busca, numa seção própria (I45).

use std::fmt::Write;
use std::sync::Arc;

use crate::connection::{Connection, McpTool};
use crate::fence::fenced_as;
use crate::resources;
use crate::servers::{Servers, State, unknown_server};

/// O máximo de tools num resultado.
pub const MAX_RESULTS: usize = 20;

/// Quantas das primeiras tools tentam a forma com o schema completo, e o orçamento delas.
const FULL_ENTRIES: usize = 2;
const FULL_BUDGET: usize = 16 * 1024;
/// Até qual tool vale a forma com a lista de parâmetros, e o orçamento dela.
const COMPACT_ENTRIES: usize = 10;
const COMPACT_BUDGET: usize = 30 * 1024;
/// O orçamento das tools na forma mínima.
const MINIMAL_BUDGET: usize = 31 * 1024;

/// O tamanho máximo da descrição na forma completa e nas outras.
const FULL_DESCRIPTION: usize = 16 * 1024;
const SHORT_DESCRIPTION: usize = 1024;

/// Quantos servidores as linhas do fim citam pelo nome.
const NAMED_SERVERS: usize = 10;

const FOOTER: &str = "Only the tools shown with a JSON schema are ready for invoke_mcp_tool. Never \
                      guess arguments: search a tool's exact ID to see its schema, or narrow the \
                      query or filter by server.";

/// Uma tool que casou com a busca, com o servidor dela, ou `None` numa tool de resources.
struct Match<'a> {
    server: Option<&'a str>,
    tool: &'a McpTool,
    score: u32,
    exact: bool,
}

/// As tools que casam com `query`, em todos os servidores ou só em `server`, depois de esperar os
/// que ainda conectam. A consulta vazia lista todas. Um servidor que não está declarado é um erro.
pub async fn search(
    servers: &Servers,
    query: &str,
    server: Option<&str>,
) -> Result<String, String> {
    let settled = servers.settled().await;
    if let Some(name) = server
        && !settled.iter().any(|(declared, _)| declared == name)
    {
        return Err(unknown_server(name, &settled));
    }
    let connected: Vec<(&str, &Arc<Connection>)> = settled
        .iter()
        .filter_map(|(name, state)| match state {
            State::Ready(connection) => Some((name.as_str(), connection)),
            _ => None,
        })
        .collect();
    let searched: Vec<_> = connected
        .iter()
        .filter(|(name, _)| server.is_none_or(|wanted| wanted == *name))
        .collect();
    let builtins: Vec<McpTool> = if searched.iter().any(|(_, found)| found.resources) {
        resources::tools().into()
    } else {
        Vec::new()
    };
    let matches = ranked(searched.into_iter(), &builtins, query);
    let mut output = listing(&matches, query);
    let shown: Vec<&str> = matches
        .iter()
        .take(MAX_RESULTS)
        .filter_map(|found| found.server)
        .collect();
    let others: Vec<&str> = connected
        .iter()
        .map(|(name, _)| *name)
        .filter(|name| !shown.contains(name))
        .collect();
    if !others.is_empty() {
        let _ = write!(output, "\n\nOther connected servers: {}.", named(&others));
    }
    for (name, state) in &settled {
        match state {
            State::Connecting => {
                let _ = write!(
                    output,
                    "\n\nServer `{name}` is still connecting: search again in a moment to see its \
                     tools."
                );
            }
            State::Failed(reason) => {
                let _ = write!(output, "\n\nServer `{name}` is unavailable: {reason}.");
            }
            State::Ready(_) => {}
        }
    }
    Ok(output)
}

/// As tools que casam, dos servidores e as de resources, da que casa mais para a que casa menos,
/// e pelo id no empate.
fn ranked<'a>(
    connected: impl Iterator<Item = &'a (&'a str, &'a Arc<Connection>)>,
    builtins: &'a [McpTool],
    query: &str,
) -> Vec<Match<'a>> {
    let query = query.trim();
    let words: Vec<String> = query
        .to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect();
    let words = &words;
    let mut matches: Vec<Match<'a>> = connected
        .flat_map(|&(server, connection)| {
            connection
                .tools
                .iter()
                .filter_map(move |tool| matched(Some(server), tool, query, words))
        })
        .chain(
            builtins
                .iter()
                .filter_map(|tool| matched(None, tool, query, words)),
        )
        .collect();
    matches.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.tool.id.cmp(&b.tool.id))
    });
    matches
}

/// A tool, se casa com a consulta: pelo id ou pelo nome exatos, ou pelas palavras.
fn matched<'a>(
    server: Option<&'a str>,
    tool: &'a McpTool,
    query: &str,
    words: &[String],
) -> Option<Match<'a>> {
    let exact = !query.is_empty()
        && (tool.id.eq_ignore_ascii_case(query) || tool.name.eq_ignore_ascii_case(query));
    let score = if exact {
        u32::MAX
    } else {
        score(server.unwrap_or_default(), tool, words)?
    };
    Some(Match {
        server,
        tool,
        score,
        exact,
    })
}

/// Quanto a tool casa com as palavras: o nome pesa mais que o servidor, e ele mais que a
/// descrição. `None` quando nenhuma palavra casa; sem palavras, toda tool casa.
fn score(server: &str, tool: &McpTool, words: &[String]) -> Option<u32> {
    if words.is_empty() {
        return Some(0);
    }
    let name = tool.name.to_lowercase();
    let server = server.to_lowercase();
    let description = tool.description.to_lowercase();
    let score = words
        .iter()
        .map(|word| {
            3 * u32::from(name.contains(word.as_str()))
                + 2 * u32::from(server.contains(word.as_str()))
                + u32::from(description.contains(word.as_str()))
        })
        .sum();
    (score > 0).then_some(score)
}

/// As tools da busca, cada uma na maior forma que cabe no orçamento, e a linha que conta quantas
/// apareceram.
fn listing(matches: &[Match<'_>], query: &str) -> String {
    if matches.is_empty() {
        return if query.trim().is_empty() {
            "No MCP tools are available.".to_owned()
        } else {
            format!("No MCP tool matches `{}`.", query.trim())
        };
    }
    let mut output = String::new();
    let mut shown = 0;
    let mut last_server = None;
    for (index, found) in matches.iter().take(MAX_RESULTS).enumerate() {
        let heading = match found.server {
            _ if last_server == Some(found.server) => String::new(),
            Some(server) => format!("## Server `{server}`\n\n"),
            None => "## MCP resources\n\n".to_owned(),
        };
        let Some(entry) = entry(found, index, output.len() + heading.len()) else {
            break;
        };
        if !output.is_empty() {
            output.push_str("\n\n");
        }
        output.push_str(&heading);
        output.push_str(&entry);
        last_server = Some(found.server);
        shown += 1;
    }
    let _ = write!(
        output,
        "\n\nShowing {shown} of {} matching tools. {FOOTER}",
        matches.len()
    );
    output
}

/// A tool na maior forma que cabe no orçamento, depois de `used` bytes, ou `None` quando nem a
/// mínima cabe.
fn entry(found: &Match<'_>, index: usize, used: usize) -> Option<String> {
    let tool = found.tool;
    if found.exact || index < FULL_ENTRIES {
        let full = full(tool);
        if found.exact || used + full.len() <= FULL_BUDGET {
            return Some(full);
        }
    }
    if index < COMPACT_ENTRIES {
        let compact = compact(tool);
        if used + compact.len() <= COMPACT_BUDGET {
            return Some(compact);
        }
    }
    let minimal = minimal(tool);
    (used + minimal.len() <= MINIMAL_BUDGET).then_some(minimal)
}

fn full(tool: &McpTool) -> String {
    let schema = serde_json::to_string(&*tool.schema).unwrap_or_default();
    format!(
        "### `{}`\n\n{}\n\n{}",
        tool.id,
        description(tool, FULL_DESCRIPTION),
        fenced_as("json", &schema)
    )
}

fn compact(tool: &McpTool) -> String {
    let required: Vec<&str> = tool
        .schema
        .get("required")
        .and_then(|required| required.as_array())
        .map(|required| required.iter().filter_map(|name| name.as_str()).collect())
        .unwrap_or_default();
    let parameters: Vec<String> = tool
        .schema
        .get("properties")
        .and_then(|properties| properties.as_object())
        .map(|properties| {
            properties
                .keys()
                .map(|name| {
                    let mark = if required.contains(&name.as_str()) {
                        "*"
                    } else {
                        ""
                    };
                    format!("`{name}`{mark}")
                })
                .collect()
        })
        .unwrap_or_default();
    let parameters = if parameters.is_empty() {
        "Parameters: none".to_owned()
    } else {
        format!("Parameters: {} (`*` = required)", parameters.join(", "))
    };
    format!(
        "### `{}`\n\n{}\n\n{parameters}. Search its exact ID for the full schema before calling it.",
        tool.id,
        description(tool, SHORT_DESCRIPTION)
    )
}

fn minimal(tool: &McpTool) -> String {
    format!(
        "### `{}`\n\n{}\n\nSchema omitted: search its exact ID for the full schema before calling \
         it.",
        tool.id,
        description(tool, SHORT_DESCRIPTION)
    )
}

/// A descrição da tool cortada em `limit` bytes, ou o aviso de que ela não tem.
fn description(tool: &McpTool, limit: usize) -> String {
    let text = tool.description.trim();
    if text.is_empty() {
        return "(no description)".to_owned();
    }
    if text.len() <= limit {
        return text.to_owned();
    }
    let cut = (0..=limit)
        .rev()
        .find(|&at| text.is_char_boundary(at))
        .unwrap_or_default();
    format!("{}…", &text[..cut])
}

/// Os nomes entre crases, até [`NAMED_SERVERS`], e quantos sobram.
fn named(names: &[&str]) -> String {
    let listed: Vec<String> = names
        .iter()
        .take(NAMED_SERVERS)
        .map(|name| format!("`{name}`"))
        .collect();
    let rest = names.len().saturating_sub(NAMED_SERVERS);
    if rest == 0 {
        listed.join(", ")
    } else {
        format!("{} and {rest} more", listed.join(", "))
    }
}

#[cfg(test)]
#[path = "search_tests.rs"]
mod tests;
