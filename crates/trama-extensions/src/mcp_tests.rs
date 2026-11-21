// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use serde_json::json;

use super::*;

fn http(url: &str) -> McpEndpoint {
    McpEndpoint::Http {
        url: url.to_owned(),
        headers: BTreeMap::new(),
    }
}

#[test]
fn a_declaration_without_type_is_stdio_with_a_command_and_http_with_a_url() {
    assert_eq!(
        McpEndpoint::parse(&json!({
            "command": "srv",
            "args": ["-v"],
            "env": {"A": "1", "B": null},
        })),
        Ok(McpEndpoint::Stdio {
            command: "srv".to_owned(),
            args: vec!["-v".to_owned()],
            env: BTreeMap::from([("A".to_owned(), "1".to_owned())]),
        })
    );
    assert_eq!(
        McpEndpoint::parse(&json!({"url": "https://exemplo.com/mcp"})),
        Ok(http("https://exemplo.com/mcp"))
    );
    assert_eq!(
        McpEndpoint::parse(&json!({"type": "streamable-http", "url": "https://exemplo.com/mcp"})),
        Ok(http("https://exemplo.com/mcp"))
    );
}

#[test]
fn a_declaration_that_is_wrong_says_what_is_wrong() {
    let refused = |declaration: Value| match McpEndpoint::parse(&declaration) {
        Err(McpRefusal::Invalid(message)) => message,
        other => panic!("{other:?}"),
    };

    assert_eq!(
        refused(json!("srv")),
        "a declaração do servidor precisa ser um objeto"
    );
    assert_eq!(refused(json!({"type": 1})), "o `type` precisa ser um texto");
    assert_eq!(
        refused(json!({})),
        "falta o `command` de um servidor stdio ou o `url` de um servidor http"
    );
    assert_eq!(
        refused(json!({"type": "http", "url": " "})),
        "o `url` precisa dizer o endereço do servidor"
    );
    assert_eq!(
        refused(json!({"command": "srv", "args": [1]})),
        "o `args` precisa ser uma lista de textos"
    );
    assert_eq!(
        refused(json!({"command": "srv", "args": "-v"})),
        "o `args` precisa ser uma lista de textos"
    );
    assert_eq!(
        refused(json!({"url": "https://exemplo.com", "headers": {"A": 1}})),
        "o `headers` precisa ser um objeto de textos"
    );
    assert_eq!(
        refused(json!({"url": "https://exemplo.com", "headers": []})),
        "o `headers` precisa ser um objeto de textos"
    );
}

#[test]
fn a_transport_that_trama_does_not_speak_is_unsupported() {
    let refusal = McpEndpoint::parse(&json!({"type": "sdk"})).unwrap_err();

    assert_eq!(
        refusal,
        McpRefusal::Unsupported("o transporte `sdk` não é falado pelo Trama".to_owned())
    );
    assert_eq!(
        refusal.to_string(),
        "o transporte `sdk` não é falado pelo Trama"
    );
}
