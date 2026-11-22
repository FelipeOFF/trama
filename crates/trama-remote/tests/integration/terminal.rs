//! O `terminal/run`: o comando no checkout remoto, sem sandbox e sem filtro de saída, com o prazo
//! pedido e o cancelamento que mata o grupo de processos e devolve a saída até ali.

use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::common::{Fixture, PATIENCE};

/// Espera o arquivo aparecer com o texto inteiro, terminado em linha.
pub async fn written(path: &Path) -> String {
    let start = Instant::now();
    loop {
        if let Ok(text) = std::fs::read_to_string(path)
            && text.ends_with('\n')
        {
            return text.trim().to_owned();
        }
        assert!(
            start.elapsed() < PATIENCE,
            "{} não apareceu",
            path.display()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Se o processo ainda existe.
fn alive(pid: &str) -> bool {
    std::process::Command::new("kill")
        .args(["-0", pid])
        .status()
        .unwrap()
        .success()
}

/// Espera o processo sumir.
pub async fn gone(pid: &str) {
    let start = Instant::now();
    while alive(pid) {
        assert!(start.elapsed() < PATIENCE, "o processo {pid} sobreviveu");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn the_command_runs_in_the_checkout_and_the_home_on_request() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    let checkout = remote.run("pwd -P").await;
    let home = remote
        .tool("terminal/run", json!({"command": "pwd -P", "home": true}))
        .await;
    let failed = remote
        .tool("terminal/run", json!({"command": "echo falhou; exit 4"}))
        .await;

    let real = |path: &Path| path.canonicalize().unwrap().display().to_string();
    assert_eq!(
        checkout,
        format!("{}\nProcess exited with code 0", real(&fixture.checkout()))
    );
    assert_eq!(
        home["content"],
        format!("{}\nProcess exited with code 0", real(&fixture.home()))
    );
    assert_eq!(
        failed,
        json!({"content": "falhou\nProcess exited with code 4", "is_error": true, "touched": []})
    );
}

#[tokio::test]
async fn the_output_is_the_command_output_without_any_filter() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    let output = remote
        .run("i=0; while [ $i -lt 300 ]; do echo 'linha repetida'; i=$((i+1)); done")
        .await;

    let expected = format!(
        "{}Process exited with code 0",
        "linha repetida\n".repeat(300)
    );
    assert_eq!(output, expected);
}

#[tokio::test]
async fn the_requested_timeout_kills_the_command_and_returns_the_output_so_far() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;
    let pid_file = fixture.dir().join("pid");
    let command = format!(
        "echo antes; sleep 600 & echo $! > '{}'; wait",
        pid_file.display()
    );

    let result = remote
        .tool(
            "terminal/run",
            json!({"command": command, "timeout_ms": 1500}),
        )
        .await;

    let content = result["content"].as_str().unwrap();
    assert!(
        content.starts_with("antes\nCommand timed out after 1500 ms"),
        "{content}"
    );
    assert_eq!(result["is_error"], true);
    gone(&written(&pid_file).await).await;
}

#[tokio::test]
async fn a_cancellation_kills_the_process_group_and_returns_the_output_so_far() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;
    let pid_file = fixture.dir().join("pid");
    let command = format!(
        "echo antes; sleep 600 & echo $! > '{}'; wait",
        pid_file.display()
    );

    let id = remote
        .send("terminal/run", json!({"input": {"command": command}}))
        .await;
    let pid = written(&pid_file).await;
    remote.notify("$/cancelRequest", json!({"id": id})).await;
    let reply = remote.receive().await;

    assert_eq!(reply["id"], id, "{reply}");
    assert_eq!(
        reply["result"],
        json!({
            "content": "antes\nCommand was interrupted by the user",
            "is_error": true,
            "touched": [],
        })
    );
    gone(&pid).await;
}

#[tokio::test]
async fn a_cancellation_of_a_finished_or_unknown_request_changes_nothing() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;

    let reply = remote.request("$/cancelRequest", json!({"id": 999})).await;
    let bad = remote.request("$/cancelRequest", json!({"nada": 1})).await;
    remote.notify("$/cancelRequest", json!({"nada": 1})).await;
    let output = remote.run("echo segue").await;

    assert_eq!(reply["result"], serde_json::Value::Null, "{reply}");
    assert_eq!(bad["error"]["code"], -32602, "{bad}");
    assert_eq!(output, "segue\nProcess exited with code 0");
}

#[tokio::test]
async fn other_requests_are_answered_while_a_command_runs() {
    let fixture = Fixture::new();
    fixture.write("a.txt", "a\n");
    let mut remote = fixture.initialized(fixture.params()).await;
    let gate = fixture.dir().join("gate");
    let command = format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done; echo fim",
        gate.display()
    );

    let slow = remote
        .send("terminal/run", json!({"input": {"command": command}}))
        .await;
    let read = remote.request("files/list", json!({"input": {}})).await;
    std::fs::write(&gate, "").unwrap();
    let finished = remote.receive().await;

    assert!(
        read["result"]["content"]
            .as_str()
            .unwrap()
            .contains("a.txt"),
        "{read}"
    );
    assert_eq!(finished["id"], slow);
    assert_eq!(
        finished["result"]["content"],
        "fim\nProcess exited with code 0"
    );
}
