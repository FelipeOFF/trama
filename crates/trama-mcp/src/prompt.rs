//! A seção do prompt de sistema com os servidores MCP (I26), nas três formas da referência:
//! carregando, nenhum e com servidores.

use std::fmt::Write;

use crate::servers::{Servers, State};

/// Quantos servidores a seção cita pelo nome, e quantos bytes os nomes ocupam no máximo.
const NAMED: usize = 10;
const NAMES_BUDGET: usize = 1024;

const HEADING: &str = "## MCP servers";

/// A seção com os servidores como estão agora. Enquanto algum conecta, ela diz que a busca
/// espera por eles; sem nenhum conectado, que não há servidor; senão, cita os conectados.
pub fn section(servers: &Servers) -> String {
    let snapshot = servers.snapshot();
    if snapshot
        .iter()
        .any(|(_, state)| matches!(state, State::Connecting))
    {
        return format!(
            "{HEADING}\n\nThe MCP servers are still connecting. `search_mcp_tools` waits for \
             them before it searches."
        );
    }
    let connected: Vec<&str> = snapshot
        .iter()
        .filter(|(_, state)| matches!(state, State::Ready(_)))
        .map(|(name, _)| name.as_str())
        .collect();
    if connected.is_empty() {
        return format!("{HEADING}\n\nNo MCP servers are currently available.");
    }
    let mut lines = Vec::new();
    let mut used = 0;
    for name in &connected {
        let line = format!("- `{}`", name.replace('`', ""));
        if lines.len() == NAMED || used + line.len() > NAMES_BUDGET {
            break;
        }
        used += line.len() + 1;
        lines.push(line);
    }
    let omitted = connected.len() - lines.len();
    let mut section = format!(
        "{HEADING}\n\nThese MCP servers are connected:\n{}",
        lines.join("\n")
    );
    if omitted > 0 {
        let _ = write!(section, "\n\n{omitted} additional servers omitted.");
    }
    section.push_str(
        "\n\nFind a server's tools with `search_mcp_tools`, then call one with \
         `invoke_mcp_tool`.",
    );
    section
}
