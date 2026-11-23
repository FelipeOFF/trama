//! A seção do prompt de sistema com os servidores MCP (I26, J33): os servidores configurados para
//! a thread, sem o estado de conexão de nenhum, para o prefixo do prompt não mudar enquanto eles
//! conectam. O estado sai no resultado da busca e da chamada.

use std::fmt::Write;

/// Quantos servidores a seção cita pelo nome, e quantos bytes os nomes ocupam no máximo.
const NAMED: usize = 10;
const NAMES_BUDGET: usize = 1024;

const HEADING: &str = "## MCP servers";

/// A seção com os servidores configurados, `names` em ordem de nome. Ela só depende dos nomes:
/// nem do relógio nem de qual servidor já conectou.
pub fn section(names: &[String]) -> String {
    let mut lines = Vec::new();
    let mut used = 0;
    for name in names {
        let line = format!("- `{}`", name.replace('`', ""));
        if lines.len() == NAMED || used + line.len() > NAMES_BUDGET {
            break;
        }
        used += line.len() + 1;
        lines.push(line);
    }
    let omitted = names.len() - lines.len();
    let mut section = format!(
        "{HEADING}\n\nThese MCP servers are configured for this thread:\n{}",
        lines.join("\n")
    );
    if omitted > 0 {
        let _ = write!(section, "\n\n{omitted} additional servers omitted.");
    }
    section.push_str(
        "\n\nFind a server's tools with `search_mcp_tools`, then call one with \
         `invoke_mcp_tool`. Both say when a server is still connecting or unavailable.",
    );
    section
}
