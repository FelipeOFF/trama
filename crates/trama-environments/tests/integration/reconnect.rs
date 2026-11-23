//! A reconexão do cliente dos ambientes (R20): a sessão com o `trama-remote` que cai é reaberta uma
//! vez, pela mestra ou por uma mestra nova, a chamada que estava em andamento volta como erro sem
//! ser reenviada, e uma reconexão que falha deixa o ambiente indisponível naquela chamada.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_environments::{Auth, Client, Error};
use trama_remote_protocol::{
    EnvironmentKind, InitializeParams, PROTOCOL_VERSION, RedactionConfig, ToolResult, method,
};

use crate::common::fakes::remote_binaries;
use crate::support::{Remote, eventually};

const VERSION: &str = "0.1.0";

fn params() -> InitializeParams {
    InitializeParams {
        protocol_version: PROTOCOL_VERSION,
        trama_version: VERSION.to_owned(),
        kind: EnvironmentKind::Ssh,
        // Sem raiz, o checkout é o home do lado de lá.
        root: "".into(),
        repositories: Vec::new(),
        redaction: RedactionConfig::default(),
        env: BTreeMap::default(),
        login_timeout_secs: None,
        file_index_refresh_secs: None,
        provider_env_vars: Vec::new(),
    }
}

/// O ambiente com dois arquivos no home e o cliente conectado a ele.
async fn connected(remote: &Remote) -> Client {
    let home = remote.fakes.remote_home();
    std::fs::write(home.join("um.txt"), "primeiro\n").unwrap();
    std::fs::write(home.join("dois.txt"), "segundo\n").unwrap();
    let transport = remote.ssh("10m", Auth::Default);
    Client::connect(transport, &remote_binaries(), VERSION, params())
        .await
        .unwrap()
}

async fn read(client: &Client, path: &str) -> Result<ToolResult, Error> {
    client
        .call(method::FILES_READ, json!({ "input": { "path": path } }))
        .await
}

/// Quantas vezes as sessões receberam a leitura do arquivo.
fn reads_of(remote: &Remote, path: &str) -> usize {
    remote
        .fakes
        .calls("ssh")
        .iter()
        .flat_map(crate::common::fakes::Call::requests)
        .filter(|request| {
            request["method"] == method::FILES_READ && request["params"]["input"]["path"] == path
        })
        .count()
}

fn masters(remote: &Remote) -> usize {
    remote
        .fakes
        .calls("ssh")
        .iter()
        .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .count()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_drops_mid_call_is_reopened_once_over_the_master_and_the_call_is_not_sent_again()
 {
    let remote = Remote::new();
    let client = connected(&remote).await;
    assert!(
        read(&client, "um.txt")
            .await
            .unwrap()
            .content
            .contains("primeiro")
    );

    remote.fakes.drop_session();
    let dropped = read(&client, "dois.txt").await.unwrap_err();

    assert!(matches!(dropped, Error::Dropped { .. }), "{dropped}");
    let message = dropped.to_string();
    assert!(message.contains("`vps`"), "{message}");
    assert!(message.contains("caiu"), "{message}");
    assert!(
        message.contains("o efeito do comando é desconhecido"),
        "{message}"
    );
    let notices = client.take_notices();
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("`vps`"), "{notices:?}");
    assert!(notices[0].contains("reconect"), "{notices:?}");
    assert!(client.take_notices().is_empty());

    let after = read(&client, "um.txt").await.unwrap();
    assert!(after.content.contains("primeiro"), "{}", after.content);
    assert_eq!(reads_of(&remote, "dois.txt"), 1);
    assert_eq!(masters(&remote), 1, "a reconexão passa pela mestra viva");
    let sessions = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| !call.requests().is_empty())
        .count();
    assert_eq!(sessions, 2);
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reconnection_checks_the_binary_hash_and_sends_it_again_before_running_it() {
    let remote = Remote::new();
    let client = connected(&remote).await;
    let installed = remote.fakes.installed(VERSION);
    std::fs::remove_file(&installed).unwrap();
    std::fs::write(&installed, "#!/bin/sh\necho trocado\n").unwrap();

    remote.fakes.drop_session();
    let dropped = read(&client, "dois.txt").await.unwrap_err();

    assert!(matches!(dropped, Error::Dropped { .. }), "{dropped}");
    assert_eq!(
        std::fs::read(&installed).unwrap(),
        std::fs::read(remote_binaries().join("trama-remote")).unwrap()
    );
    assert!(
        read(&client, "um.txt")
            .await
            .unwrap()
            .content
            .contains("primeiro")
    );
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_master_also_dropped_the_reconnection_opens_a_new_one() {
    let remote = Remote::new();
    let client = connected(&remote).await;

    remote.fakes.drop_session();
    remote.fakes.kill_masters();
    let dropped = read(&client, "dois.txt").await.unwrap_err();

    assert!(matches!(dropped, Error::Dropped { .. }), "{dropped}");
    assert_eq!(client.take_notices().len(), 1);
    assert_eq!(masters(&remote), 2);
    assert!(
        read(&client, "um.txt")
            .await
            .unwrap()
            .content
            .contains("primeiro")
    );
    assert_eq!(reads_of(&remote, "dois.txt"), 1);
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn when_the_reconnection_fails_the_call_says_the_environment_is_unavailable_with_one_try() {
    let remote = Remote::new();
    let client = connected(&remote).await;

    remote.fakes.drop_session();
    remote.fakes.kill_masters();
    remote.fakes.unreachable();
    let ssh_before = remote.fakes.calls("ssh").len();
    let failed = read(&client, "dois.txt").await.unwrap_err();

    assert!(matches!(failed, Error::Unavailable { .. }), "{failed}");
    let message = failed.to_string();
    assert!(message.contains("`vps`"), "{message}");
    assert!(message.contains("indisponível"), "{message}");
    assert!(
        message.contains("o efeito do comando é desconhecido"),
        "{message}"
    );
    assert_eq!(reads_of(&remote, "dois.txt"), 1);
    let attempts = remote.fakes.calls("ssh")[ssh_before..]
        .iter()
        .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
        .count();
    assert_eq!(attempts, 1, "uma tentativa só de reconexão na chamada");
    assert!(client.take_notices().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ended_between_calls_is_reopened_before_the_next_call_runs() {
    let remote = Remote::new();
    let client = connected(&remote).await;

    // O cliente remoto acaba sozinho, sem chamada em andamento.
    client
        .call::<Value>(method::SHUTDOWN, Value::Null)
        .await
        .unwrap();
    eventually("a sessão fechar", || client.is_closed()).await;
    let after = read(&client, "dois.txt").await.unwrap();

    assert!(after.content.contains("segundo"), "{}", after.content);
    assert_eq!(reads_of(&remote, "dois.txt"), 1);
    assert_eq!(client.take_notices().len(), 1);
    client.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_container_session_that_drops_is_reopened_by_a_new_exec() {
    let remote = Remote::new();
    std::fs::write(remote.fakes.remote_home().join("um.txt"), "primeiro\n").unwrap();
    let mut container = params();
    container.kind = EnvironmentKind::Container;
    let client = Client::connect(
        remote.docker("docker"),
        &remote_binaries(),
        VERSION,
        container,
    )
    .await
    .unwrap();

    remote.fakes.drop_session();
    let dropped = read(&client, "um.txt").await.unwrap_err();

    assert!(matches!(dropped, Error::Dropped { .. }), "{dropped}");
    assert!(
        read(&client, "um.txt")
            .await
            .unwrap()
            .content
            .contains("primeiro")
    );
    assert_eq!(remote.fakes.received(method::INITIALIZE), 2);
    client.shutdown().await;
}
