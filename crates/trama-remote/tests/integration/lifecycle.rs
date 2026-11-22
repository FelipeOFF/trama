//! O fim do cliente: a entrada que fecha ou o `shutdown` encerram o cliente e os grupos de
//! processos que ele abriu.

use std::path::Path;

use serde_json::json;

use crate::common::Fixture;
use crate::terminal::{gone, written};

fn long_sleep(pid_file: &Path) -> serde_json::Value {
    json!({"input": {"command": format!("sleep 600 & echo $! > '{}'; wait", pid_file.display())}})
}

#[tokio::test]
async fn closing_the_input_ends_the_client_and_the_commands_it_started() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;
    let pid_file = fixture.dir().join("pid");
    remote.send("terminal/run", long_sleep(&pid_file)).await;
    let sleeping = written(&pid_file).await;

    remote.close();
    let status = remote.exit().await;

    assert!(status.success(), "{status}");
    assert!(remote.stdout_closed().await);
    gone(&sleeping).await;
}

#[tokio::test]
async fn the_shutdown_answers_and_ends_the_client_and_the_commands_it_started() {
    let fixture = Fixture::new();
    let mut remote = fixture.initialized(fixture.params()).await;
    let pid_file = fixture.dir().join("pid");
    remote.send("terminal/run", long_sleep(&pid_file)).await;
    let sleeping = written(&pid_file).await;

    let reply = remote.request("shutdown", json!(null)).await;
    let status = remote.exit().await;

    assert_eq!(reply["result"], serde_json::Value::Null, "{reply}");
    assert!(status.success(), "{status}");
    gone(&sleeping).await;
}

#[tokio::test]
async fn closing_the_input_before_the_initialize_ends_the_client() {
    let fixture = Fixture::new();
    let mut remote = fixture.spawn();

    remote.close();

    assert!(remote.exit().await.success());
}
