#![cfg(test)]

use std::os::unix::fs::PermissionsExt;
use std::process::Stdio;
use std::time::Duration;

/// Quanto o teste espera o agente falso sair: folgado para a máquina carregada.
const PATIENCE: Duration = Duration::from_secs(60);

#[tokio::test]
async fn a_launch_record_write_error_terminates_instead_of_retrying_forever() {
    let directory = tempfile::tempdir().unwrap();
    std::fs::write(directory.path().join("script.json"), "[[]]").unwrap();
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
    let output = tokio::time::timeout(
        PATIENCE,
        tokio::process::Command::new(env!("CARGO_BIN_EXE_trama-acp-fake-agent"))
            .arg(directory.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .output(),
    )
    .await;
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let output = output
        .expect("the fake agent kept retrying an unwritable directory")
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Permission denied"));
    assert!(!directory.path().join("launch-0.json").exists());
}

#[tokio::test]
async fn waiting_for_a_response_skips_requests_and_responses_with_another_id() {
    use tokio::io::AsyncWriteExt as _;

    let directory = tempfile::tempdir().unwrap();
    std::fs::write(
        directory.path().join("script.json"),
        r#"[[{"response":42},{"exit":0}]]"#,
    )
    .unwrap();
    let mut child = tokio::process::Command::new(env!("CARGO_BIN_EXE_trama-acp-fake-agent"))
        .arg(directory.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let messages = [
        serde_json::json!({"jsonrpc":"2.0", "id":42, "method":"noise"}),
        serde_json::json!({"jsonrpc":"2.0", "id":99, "result":null}),
        serde_json::json!({"jsonrpc":"2.0", "id":42, "result":null}),
    ];
    let mut stdin = child.stdin.take().unwrap();
    for message in &messages {
        stdin
            .write_all(format!("{message}\n").as_bytes())
            .await
            .unwrap();
    }
    drop(stdin);
    let output = tokio::time::timeout(PATIENCE, child.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let received = std::fs::read_to_string(directory.path().join("received-0.jsonl")).unwrap();
    let received: Vec<serde_json::Value> = received
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(received, messages);
}
