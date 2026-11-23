//! A sessão com o `trama-remote` sobre a mestra: uma por processo, com vários pedidos sem um `ssh`
//! novo por pedido.

use std::collections::BTreeMap;

use serde_json::{Value, json};
use trama_environments::{Auth, Error, Session, install};
use trama_remote_protocol::{
    EnvironmentKind, InitializeParams, InitializeResult, PROTOCOL_VERSION, RedactionConfig,
    ToolResult, method,
};

use crate::common::fakes::remote_binaries;
use crate::support::Remote;

const VERSION: &str = "0.1.0";

#[tokio::test(flavor = "multi_thread")]
async fn many_requests_go_through_one_session_without_a_new_ssh_per_call() {
    let remote = Remote::new();
    std::fs::write(remote.fakes.remote_home().join("nota.txt"), "conteúdo\n").unwrap();
    let binaries = remote_binaries();
    remote
        .fakes
        .preinstall(VERSION, &binaries.join("trama-remote"));
    let transport = remote.ssh("10m", Auth::Default);
    let installed = install(&transport, &binaries, VERSION).await.unwrap();
    let session = Session::open(&transport, &installed).await.unwrap();
    let initialized: InitializeResult = session
        .initialize(&InitializeParams {
            protocol_version: PROTOCOL_VERSION,
            trama_version: VERSION.to_owned(),
            kind: EnvironmentKind::Ssh,
            root: installed.home.clone().into(),
            repositories: Vec::new(),
            redaction: RedactionConfig::default(),
            env: BTreeMap::default(),
            login_timeout_secs: None,
            file_index_refresh_secs: None,
            provider_env_vars: Vec::new(),
        })
        .await
        .unwrap();
    assert_eq!(initialized.version, VERSION);
    let before = remote.fakes.calls("ssh").len();

    for _ in 0..4 {
        let read: ToolResult = session
            .request(
                method::FILES_READ,
                json!({ "input": { "path": "nota.txt" } }),
            )
            .await
            .unwrap();
        assert!(read.content.contains("conteúdo"), "{}", read.content);
    }
    let unknown = session
        .request::<Value>("files/nenhum", Value::Null)
        .await
        .unwrap_err();
    session.shutdown().await;

    assert!(matches!(unknown, Error::Remote { .. }), "{unknown}");
    assert_eq!(remote.fakes.calls("ssh").len(), before);
    let sessions: Vec<_> = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| !call.requests().is_empty())
        .collect();
    assert_eq!(sessions.len(), 1);
    let methods: Vec<Value> = sessions[0]
        .requests()
        .iter()
        .map(|request| request["method"].clone())
        .collect();
    assert_eq!(methods[0], "initialize");
    assert_eq!(
        methods.iter().filter(|name| **name == "files/read").count(),
        4
    );
    let after = session
        .request::<Value>(
            method::FILES_READ,
            json!({ "input": { "path": "nota.txt" } }),
        )
        .await
        .unwrap_err();
    assert!(after.to_string().contains("fechou"), "{after}");
    transport.disconnect().await.unwrap();
}
