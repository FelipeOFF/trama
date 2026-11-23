//! O JSON-RPC pela entrada e pela saída padrão: os erros do protocolo não derrubam o cliente, e o
//! `initialize` diz a versão e o hash do executável e recusa outra versão do protocolo.

use std::fmt::Write as _;

use serde_json::json;
use sha2::{Digest, Sha256};

use crate::common::Fixture;

#[tokio::test]
async fn a_line_that_is_not_json_is_a_parse_error_and_the_client_goes_on() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();

    remote.send_line("isto não é json").await;
    let reply = remote.receive().await;

    assert_eq!(reply["error"]["code"], -32700, "{reply}");
    assert_eq!(reply["id"], serde_json::Value::Null, "{reply}");
    let reply = remote.request("initialize", fixture.params()).await;
    assert!(reply.get("result").is_some(), "{reply}");
}

#[tokio::test]
async fn json_that_is_not_a_request_is_an_invalid_request() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();

    remote.send_line(r#"{"jsonrpc": "2.0", "id": 7}"#).await;
    let missing_method = remote.receive().await;
    remote.send_line("[1, 2]").await;
    let batch = remote.receive().await;
    remote
        .send_line(r#"{"jsonrpc": "1.0", "id": 8, "method": "shutdown"}"#)
        .await;
    let old_version = remote.receive().await;

    assert_eq!(missing_method["error"]["code"], -32600, "{missing_method}");
    assert_eq!(missing_method["id"], 7, "{missing_method}");
    assert_eq!(batch["error"]["code"], -32600, "{batch}");
    assert_eq!(old_version["error"]["code"], -32600, "{old_version}");
    assert_eq!(old_version["id"], 8, "{old_version}");
}

#[tokio::test]
async fn any_method_before_the_initialize_is_an_error() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "um\n");
    let mut remote = fixture.spawn();

    let read = remote
        .request("files/read", json!({"input": {"path": "a.txt"}}))
        .await;
    let terminal = remote
        .request("terminal/run", json!({"input": {"command": "true"}}))
        .await;

    assert_eq!(read["error"]["code"], -32002, "{read}");
    assert_eq!(terminal["error"]["code"], -32002, "{terminal}");
    assert!(
        read["error"]["message"]
            .as_str()
            .unwrap()
            .contains("initialize"),
        "{read}"
    );
}

#[tokio::test]
async fn an_unknown_method_is_an_error_and_an_unknown_notification_has_no_answer() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    remote.notify("files/whatever", json!({})).await;
    let reply = remote.request("files/whatever", json!({})).await;

    assert_eq!(reply["error"]["code"], -32601, "{reply}");
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("files/whatever"),
        "{reply}"
    );
}

#[tokio::test]
async fn the_initialize_answers_the_version_and_the_hash_of_the_executable() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();

    let result = remote.call("initialize", fixture.params()).await;

    let executable = std::fs::read(env!("CARGO_BIN_EXE_trama-remote")).unwrap();
    let hash = Sha256::digest(&executable)
        .iter()
        .fold(String::new(), |mut hash, byte| {
            write!(hash, "{byte:02x}").unwrap();
            hash
        });
    assert_eq!(result["version"], env!("CARGO_PKG_VERSION"), "{result}");
    assert_eq!(result["sha256"], hash, "{result}");
}

#[tokio::test]
async fn another_protocol_version_is_refused_with_both_versions() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();
    let mut params = fixture.params();
    params["protocol_version"] = json!(42);

    let reply = remote.request("initialize", params).await;

    assert_eq!(reply["error"]["code"], -32001, "{reply}");
    let message = reply["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("versão 42") && message.contains("versão 1"),
        "{message}"
    );
    let reply = remote.request("files/list", json!({"input": {}})).await;
    assert_eq!(reply["error"]["code"], -32002, "{reply}");
}

#[tokio::test]
async fn initialize_params_that_do_not_read_are_invalid_params() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();

    let missing_root = remote
        .request(
            "initialize",
            json!({"protocol_version": 1, "trama_version": "0.1.0", "kind": "ssh"}),
        )
        .await;
    let mut bad_pattern = fixture.params();
    bad_pattern["redaction"] = json!({"patterns": [{"type": "meu", "regex": "("}]});
    let bad_pattern = remote.request("initialize", bad_pattern).await;
    let mut bad_allow = fixture.params();
    bad_allow["redaction"] = json!({"allow": ["qualquer"]});
    let bad_allow = remote.request("initialize", bad_allow).await;

    assert_eq!(missing_root["error"]["code"], -32602, "{missing_root}");
    assert_eq!(bad_pattern["error"]["code"], -32602, "{bad_pattern}");
    assert_eq!(bad_allow["error"]["code"], -32602, "{bad_allow}");
}

#[tokio::test]
async fn a_second_initialize_is_refused() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    let reply = remote.request("initialize", fixture.params()).await;

    assert_eq!(reply["error"]["code"], -32003, "{reply}");
}

#[tokio::test]
async fn the_params_of_a_tool_without_an_input_are_invalid_params() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    let reply = remote.request("files/read", json!({"path": "a.txt"})).await;

    assert_eq!(reply["error"]["code"], -32602, "{reply}");
}

#[tokio::test]
async fn an_initialize_error_comes_out_redacted_by_the_environment_values_and_the_patterns() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();
    let value = "valor-do-env-do-vps-456";
    let token = ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat();
    let mut params = fixture.params();
    params["env"] = json!({ "DEPLOY_TOKEN": value });
    params["redaction"] =
        json!({"patterns": [{"type": "meu", "regex": format!("({value} {token}")}]});

    let reply = remote.request("initialize", params).await;

    let message = reply["error"]["message"].as_str().unwrap();
    assert!(!message.contains(value), "{message}");
    assert!(!message.contains(&token), "{message}");
    assert!(message.contains("[redacted:DEPLOY_TOKEN]"), "{message}");
    assert!(message.contains("[redacted:github-token]"), "{message}");
}
