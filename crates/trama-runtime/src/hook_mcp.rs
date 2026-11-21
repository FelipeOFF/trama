//! O MCP que os hooks de uma thread veem (I26, I47 do grill do M4b): os outros nomes de cada
//! servidor deduplicado, que também casam nos matchers.

use std::sync::Arc;

use trama_extensions::tool_names::MCP_PREFIX;

use crate::mcp::McpList;

/// O MCP dos hooks de uma thread.
#[derive(Debug, Clone, Default)]
pub struct HookMcp {
    /// Cada servidor que vale, com os nomes que outras fontes deram ao mesmo endpoint.
    names: Arc<Vec<(String, Vec<String>)>>,
}

impl HookMcp {
    /// O MCP dos hooks com os servidores da lista.
    pub fn new(list: &McpList) -> Self {
        Self {
            names: Arc::new(
                list.servers
                    .iter()
                    .map(|server| (server.name.clone(), server.aliases.clone()))
                    .collect(),
            ),
        }
    }

    /// Os outros nomes de uma tool MCP como o hook a vê (`mcp__<servidor>__<tool>`): os do mesmo
    /// servidor pelos outros nomes dele. Nenhum numa tool que não é MCP.
    pub fn aliases(&self, name: &str) -> Vec<String> {
        let Some(id) = name.strip_prefix(MCP_PREFIX) else {
            return Vec::new();
        };
        let Some((_, tool)) = id.split_once("__") else {
            return Vec::new();
        };
        let server = self
            .names
            .iter()
            .find(|(server, _)| trama_mcp::tool_id(server, tool).as_deref() == Some(id));
        let Some((_, aliases)) = server else {
            return Vec::new();
        };
        aliases
            .iter()
            .filter_map(|alias| trama_mcp::tool_id(alias, tool))
            .map(|id| format!("{MCP_PREFIX}{id}"))
            .collect()
    }
}
