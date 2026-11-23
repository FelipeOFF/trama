//! `search_mcp_tools` e `invoke_mcp_tool` (I26): o modelo acha as tools dos servidores MCP da
//! thread e chama uma pelo id, sem ver cada tool MCP como uma tool própria. As tools de resources
//! (I45) são achadas e chamadas do mesmo jeito.

use std::path::PathBuf;
use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use trama_llm::ToolDefinition;
use trama_mcp::Servers;

use super::{Tool, ToolContext, ToolFuture, ToolOutput, parse};

/// O nome da tool da busca.
pub const SEARCH: &str = "search_mcp_tools";
/// O nome da tool da chamada.
pub const INVOKE: &str = "invoke_mcp_tool";

const SEARCH_DESCRIPTION: &str = "Finds tools on the connected MCP servers. Describe the operation \
in a few words, such as \"list open issues\"; an empty query lists every tool. The first results \
show the tool's full JSON schema; for the others, search the tool's exact ID to get its schema \
before calling it. If the result says that tools were omitted, narrow the query or filter by \
server. Waits for the servers that are still connecting, and says which ones are still connecting \
or unavailable.";

const INVOKE_DESCRIPTION: &str = "Calls a tool found with search_mcp_tools, by its exact tool ID, \
with arguments that follow the tool's full JSON schema. If that schema has not appeared in this \
conversation yet, search the exact tool ID first. Never guess arguments.";

/// As duas tools do MCP, sobre os servidores da thread. As imagens dos resultados ficam em
/// `images`.
pub fn tools(servers: Arc<Servers>, images: PathBuf) -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(Search {
            servers: Arc::clone(&servers),
        }),
        Arc::new(Invoke { servers, images }),
    ]
}

struct Search {
    servers: Arc<Servers>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SearchInput {
    #[serde(default)]
    query: String,
    #[serde(default)]
    server: Option<String>,
}

impl Tool for Search {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: SEARCH.to_owned(),
            description: SEARCH_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "query": {
                        "type": "string",
                        "description": "Words for the operation, such as \"get list issues \
                                        tickets\", or a tool's exact ID. Empty lists every tool.",
                    },
                    "server": {
                        "type": "string",
                        "description": "Search only the MCP server with this name.",
                    },
                },
                "required": ["query"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        let query = input["query"].as_str().unwrap_or_default();
        match input["server"].as_str() {
            Some(server) => format!("{query} in {server}"),
            None => query.to_owned(),
        }
    }

    fn run(&self, input: Value, _: ToolContext) -> ToolFuture {
        let servers = Arc::clone(&self.servers);
        Box::pin(async move {
            let input: SearchInput = match parse(input) {
                Ok(input) => input,
                Err(error) => return ToolOutput::error(error),
            };
            trama_mcp::search(&servers, &input.query, input.server.as_deref())
                .await
                .into()
        })
    }
}

struct Invoke {
    servers: Arc<Servers>,
    images: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct InvokeInput {
    tool_id: String,
    #[serde(default)]
    arguments: Value,
}

impl Tool for Invoke {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: INVOKE.to_owned(),
            description: INVOKE_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "tool_id": {
                        "type": "string",
                        "description": "The exact tool ID that search_mcp_tools returned.",
                    },
                    "arguments": {
                        "type": "object",
                        "description": "The arguments, following the tool's full JSON schema.",
                    },
                },
                "required": ["tool_id", "arguments"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["tool_id"].as_str().unwrap_or_default().to_owned()
    }

    fn run(&self, input: Value, _: ToolContext) -> ToolFuture {
        let servers = Arc::clone(&self.servers);
        let images = self.images.clone();
        Box::pin(async move {
            let input: InvokeInput = match parse(input) {
                Ok(input) => input,
                Err(error) => return ToolOutput::error(error),
            };
            let invoked =
                trama_mcp::invoke(&servers, &input.tool_id, input.arguments, &images).await;
            ToolOutput {
                is_error: invoked.is_error,
                ..ToolOutput::ok(invoked.content)
            }
        })
    }
}
