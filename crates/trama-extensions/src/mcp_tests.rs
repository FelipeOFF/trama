// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::PathBuf;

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
#[test]
fn two_urls_are_the_same_endpoint_without_the_case_of_scheme_and_host_the_default_port_and_the_last_slash()
 {
    let same = [
        "https://exemplo.com/mcp",
        "HTTPS://Exemplo.COM/mcp",
        "https://exemplo.com:443/mcp",
        "https://exemplo.com/mcp/",
    ];
    for url in same {
        assert_eq!(
            http(url).key(),
            http("https://exemplo.com/mcp").key(),
            "{url}"
        );
    }
    assert_ne!(
        http("https://exemplo.com/MCP").key(),
        http("https://exemplo.com/mcp").key()
    );
    assert_ne!(
        http("http://exemplo.com/mcp").key(),
        http("https://exemplo.com/mcp").key()
    );
    assert_ne!(
        http("https://exemplo.com:8443/mcp").key(),
        http("https://exemplo.com/mcp").key()
    );
}

#[test]
fn two_stdio_servers_are_the_same_endpoint_by_the_command_and_the_args_without_the_env() {
    let server = |args: &[&str], env: &[(&str, &str)]| McpEndpoint::Stdio {
        command: "srv".to_owned(),
        args: args.iter().map(|arg| (*arg).to_owned()).collect(),
        env: env
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
    };

    assert_eq!(
        server(&["--a"], &[("X", "1")]).key(),
        server(&["--a"], &[]).key()
    );
    assert_ne!(server(&["--a"], &[]).key(), server(&["--b"], &[]).key());
    assert_ne!(server(&["a b"], &[]).key(), server(&["a", "b"], &[]).key());
}

#[test]
fn a_name_keeps_the_entry_of_the_first_source_and_an_endpoint_becomes_an_alias() {
    let near = McpOrigin::Instance(PathBuf::from("/i"));
    let far = McpOrigin::ClaudeUser(PathBuf::from("/u"));
    let mut catalog = McpCatalog::default();

    assert!(catalog.insert(&near, "a", http("https://a.example/mcp")));
    assert!(!catalog.insert(&far, "a", http("https://b.example/mcp")));
    assert!(catalog.insert(&far, "copia", http("https://A.example/mcp/")));
    assert!(catalog.has("copia"));

    assert_eq!(
        catalog.into_servers(),
        [McpServer {
            name: "a".to_owned(),
            endpoint: http("https://a.example/mcp"),
            origin: near,
            aliases: vec!["copia".to_owned()],
        }]
    );
}

#[test]
fn a_url_with_a_query_keeps_its_slash_and_one_that_cannot_be_read_stays_as_it_is() {
    assert_ne!(
        http("https://exemplo.com/mcp/?a=1").key(),
        http("https://exemplo.com/mcp?a=1").key()
    );
    assert_eq!(http("não é url/").key(), "url:não é url/");
}
