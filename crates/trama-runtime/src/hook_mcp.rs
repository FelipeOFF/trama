//! O MCP que os hooks de uma thread veem (I03, I26, I35, I47 do grill do M4b): os outros nomes de
//! cada servidor deduplicado, que também casam nos matchers, e a interface com que um hook
//! `mcp_tool` chama a tool de um servidor da thread.
//!
//! Um hook `mcp_tool` acha o servidor pelo nome que conecta ou por um dos outros nomes dele. Com o
//! `mcp.enabled` desligado, ou com um servidor que não está declarado, a chamada não acontece, e o
//! hook falha.

use std::sync::Arc;

use trama_extensions::tool_names::MCP_PREFIX;
use trama_hooks::{McpAnswer, McpRequest, McpSource};
use trama_mcp::Servers;

use crate::mcp::McpList;

/// O motivo da falha de um hook `mcp_tool` com o MCP desligado.
const DISABLED: &str = "o MCP está desligado (`mcp.enabled`)";

/// O MCP dos hooks de uma thread.
#[derive(Debug, Clone, Default)]
pub struct HookMcp {
    /// O `mcp.enabled`.
    enabled: bool,
    /// Os servidores da thread; nenhum com o MCP desligado ou sem servidor.
    servers: Option<Arc<Servers>>,
    /// Cada servidor que vale, com os nomes que outras fontes deram ao mesmo endpoint.
    names: Arc<Vec<(String, Vec<String>)>>,
}

impl HookMcp {
    /// O MCP dos hooks com os servidores da lista, que conectam em `servers`.
    pub fn new(list: &McpList, servers: Option<Arc<Servers>>) -> Self {
        Self {
            enabled: list.enabled,
            servers,
            names: Arc::new(
                list.servers
                    .iter()
                    .map(|server| (server.name.clone(), server.aliases.clone()))
                    .collect(),
            ),
        }
    }

    /// Os servidores da thread; nenhum com o MCP desligado ou sem servidor.
    pub const fn servers(&self) -> Option<&Arc<Servers>> {
        self.servers.as_ref()
    }

    /// Os outros nomes do servidor `server`, que também casam nos matchers.
    pub fn server_aliases(&self, server: &str) -> Vec<String> {
        self.names
            .iter()
            .find(|(name, _)| name == server)
            .map(|(_, aliases)| aliases.clone())
            .unwrap_or_default()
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

    /// A interface com que os hooks `mcp_tool` chamam as tools dos servidores.
    pub fn source(&self) -> McpSource {
        let mcp = self.clone();
        Arc::new(move |request| {
            let mcp = mcp.clone();
            Box::pin(async move { mcp.call(request).await })
        })
    }

    async fn call(&self, request: McpRequest) -> Result<McpAnswer, String> {
        if !self.enabled {
            return Err(DISABLED.to_owned());
        }
        let server = self
            .names
            .iter()
            .find(|(name, aliases)| *name == request.server || aliases.contains(&request.server))
            .map(|(name, _)| name);
        let (Some(server), Some(servers)) = (server, &self.servers) else {
            return Err(format!(
                "o servidor MCP `{}` não está declarado",
                request.server
            ));
        };
        let called = trama_mcp::call(servers, server, &request.tool, request.arguments).await?;
        Ok(McpAnswer {
            text: called.text,
            is_error: called.is_error,
        })
    }
}
