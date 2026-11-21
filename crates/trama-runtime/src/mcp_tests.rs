// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::McpSettings;
use crate::Settings;

#[test]
fn a_server_given_on_the_spot_that_is_left_out_says_where_it_came_from() {
    let settings = Settings::default().with(
        "mcp.servers",
        json!({"socket": {"type": "ws", "url": "ws://127.0.0.1:9/ws"}}),
    );

    let read = McpSettings::read(&settings).unwrap();

    assert!(read.servers.is_empty());
    assert_eq!(
        read.left_out,
        [
            "o servidor MCP `socket` nos valores dados na hora fica de fora: o transporte WebSocket \
          não é falado pelo Trama"
        ]
    );
}
