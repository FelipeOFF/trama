//! Os containers pela CLI compatível com o Docker e os devcontainers pelo `devcontainer exec`: o
//! envio, a sessão e o que o Trama nunca roda.

use std::collections::BTreeMap;

use trama_environments::{Session, install};
use trama_remote_protocol::{
    EnvironmentKind, InitializeParams, InitializeResult, PROTOCOL_VERSION, RedactionConfig,
};

use crate::common::fakes::{Call, remote_binaries};
use crate::support::Remote;

const VERSION: &str = "0.1.0";

fn params(home: &str) -> InitializeParams {
    InitializeParams {
        protocol_version: PROTOCOL_VERSION,
        trama_version: VERSION.to_owned(),
        kind: EnvironmentKind::Container,
        root: home.into(),
        repositories: Vec::new(),
        redaction: RedactionConfig::default(),
        env: BTreeMap::default(),
        login_timeout_secs: None,
        file_index_refresh_secs: None,
        provider_env_vars: Vec::new(),
    }
}

/// Nenhuma chamada sobe, para, cria ou apaga o container, nem leva variável local.
fn assert_only_cp_and_exec(calls: &[Call]) {
    for call in calls {
        let sub = call.args[0].as_str();
        assert!(["cp", "exec"].contains(&sub), "{:?}", call.args);
        assert!(
            !call.has("-e") && !call.has("--env") && !call.has("--remote-env"),
            "{:?}",
            call.args
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_container_gets_the_binary_by_cp_and_the_session_by_exec_i_with_the_set_command() {
    let remote = Remote::new();
    let transport = remote.docker("podman");

    let installed = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap();
    let session = Session::open(&transport, &installed).await.unwrap();
    let result: InitializeResult = session.initialize(&params(&installed.home)).await.unwrap();
    session.shutdown().await;

    assert!(installed.uploaded);
    assert_eq!(result.sha256, installed.sha256);
    assert!(remote.fakes.calls("docker").is_empty());
    let calls = remote.fakes.calls("podman");
    assert_only_cp_and_exec(&calls);
    let copies: Vec<&Call> = calls.iter().filter(|call| call.args[0] == "cp").collect();
    assert_eq!(copies.len(), 1);
    assert!(
        copies[0].args[2].starts_with("app-1:"),
        "{:?}",
        copies[0].args
    );
    for exec in calls.iter().filter(|call| call.args[0] == "exec") {
        assert_eq!(&exec.args[1..3], ["-i", "app-1"], "{:?}", exec.args);
    }
    let last = calls.last().unwrap();
    assert_eq!(last.requests()[0]["method"], "initialize");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_container_fails_saying_what_the_cli_said() {
    let remote = Remote::new();
    remote.fakes.set_container("outro");
    let transport = remote.docker("docker");

    let error = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap_err();

    assert!(
        error.to_string().contains("No such container: app-1"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_devcontainer_runs_by_exec_in_its_folder_and_gets_the_binary_through_the_exec_stdin() {
    let remote = Remote::new();
    remote.fakes.set_devcontainer_folder("/obra/app");
    let transport = remote.devcontainer("/obra/app");

    let installed = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap();
    let session = Session::open(&transport, &installed).await.unwrap();
    session.initialize(&params(&installed.home)).await.unwrap();
    session.shutdown().await;

    assert!(installed.uploaded);
    assert_eq!(
        std::fs::read(remote.fakes.installed(VERSION)).unwrap(),
        std::fs::read(remote_binaries().join("trama-remote")).unwrap()
    );
    let calls = remote.fakes.calls("devcontainer");
    assert!(calls.len() >= 3, "{calls:?}");
    for call in &calls {
        assert_eq!(
            &call.args[..3],
            ["exec", "--workspace-folder", "/obra/app"],
            "{:?}",
            call.args
        );
        assert!(
            !call.has("--remote-env") && !call.has("cp"),
            "{:?}",
            call.args
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cli_that_is_not_there_fails_naming_the_program_and_a_container_has_no_host_key() {
    let remote = Remote::new();
    let by_path = remote.docker("/nao/existe/docker");
    let by_name = remote.docker("docker-que-nao-existe");

    let error = by_path.run("o teste", "true", None).await.unwrap_err();
    let named = install(&by_name, &remote_binaries(), VERSION)
        .await
        .unwrap_err();

    assert!(
        matches!(&error, trama_environments::Error::Spawn { program, .. } if program == "/nao/existe/docker"),
        "{error}"
    );
    assert!(error.to_string().contains("não rodou"), "{error}");
    assert!(
        named.to_string().contains("docker-que-nao-existe"),
        "{named}"
    );
    assert!(by_name.scan_host_key().await.is_err());
    assert!(!by_name.disconnect().await.unwrap());
    assert_eq!(by_name.is_connected().await, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_that_ends_says_what_the_other_side_wrote_on_stderr() {
    let remote = Remote::new();
    let transport = remote.docker("docker");

    let child = transport
        .spawn(
            "echo 'não é json'; echo '{\"jsonrpc\":\"2.0\",\"id\":\"x\",\"result\":1}'; \
             echo 'o cliente quebrou' >&2; exec cat >/dev/null",
        )
        .await
        .unwrap();
    let session = Session::start("vps", child).unwrap();
    let ended = transport
        .spawn("echo 'sem nada' >&2; exit 3")
        .await
        .unwrap();
    let ending = Session::start("vps", ended).unwrap();

    let error = ending
        .request::<serde_json::Value>("git/status", serde_json::json!({}))
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("a conexão fechou: sem nada"),
        "{error}"
    );
    drop(session);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_platform_that_uname_does_not_name_or_an_unknown_system_fails_the_install() {
    let remote = Remote::new();
    let transport = remote.docker("docker");

    remote.fakes.set_uname("Plan9");
    let unnamed = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap_err();
    std::fs::remove_file(remote.fakes.bin().join("remote-bin").join("uname")).unwrap();
    remote.fakes.set_uname("FreeBSD amd64");
    let unknown = install(&transport, &remote_binaries(), VERSION)
        .await
        .unwrap_err();

    assert!(unnamed.to_string().contains("uname -sm"), "{unnamed}");
    assert!(unknown.to_string().contains("freebsd x86_64"), "{unknown}");
}
