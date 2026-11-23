#![cfg(test)]

//! Os servidores MCP que a sessão manda ao agente (I48, I60): o formato do v2 e do v1, os
//! transportes que o agente anuncia no `initialize` e o caminho absoluto do `command` no v2.

use crate::common;

use std::path::{Path, PathBuf};

use common::{CHECKOUT, FakeAgent, Script, within};
use serde_json::{Value, json};
use trama_acp::{Agent, McpServer, SessionBinding, SessionSetup};
use trama_core::ThreadId;

/// Os dois transportes do v2.
fn both() -> Value {
    json!({"session": {"mcp": {"stdio": {}, "http": {}}}})
}

/// Uma pasta com o executável `server`, para o PATH do agente.
fn bin_dir() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let server = dir.path().join("server");
    std::fs::write(&server, "#!/bin/sh\n").unwrap();
    let mut permissions = std::fs::metadata(&server).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut permissions, 0o755);
    std::fs::set_permissions(&server, permissions).unwrap();
    (dir, server)
}

fn docs() -> McpServer {
    McpServer::Http {
        name: "docs".to_owned(),
        url: "https://docs.example/mcp".to_owned(),
        headers: vec![
            ("X-Zeta".to_owned(), "1".to_owned()),
            ("X-Alpha".to_owned(), "2".to_owned()),
        ],
    }
}

fn local(command: &str) -> McpServer {
    McpServer::Stdio {
        name: "local".to_owned(),
        command: command.to_owned(),
        args: vec!["--flag".to_owned()],
        env: vec![("TOKEN".to_owned(), "segredo".to_owned())],
    }
}

async fn agent_with_path(fake: &FakeAgent, path: &Path) -> Agent {
    let command = fake.declared_command().env("PATH", path);
    within(Agent::start(command)).await.unwrap()
}

#[tokio::test]
async fn a_v2_session_carries_the_servers_with_the_stdio_command_found_in_the_agent_path() {
    let (bin, server) = bin_dir();
    let fake = FakeAgent::new(Script::new().handshake_with(both()).new_session("sess-1"));
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![docs(), local("server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/new")[0]["mcpServers"],
        json!([
            {"type": "http", "name": "docs", "url": "https://docs.example/mcp", "headers": [
                {"name": "X-Zeta", "value": "1"},
                {"name": "X-Alpha", "value": "2"},
            ]},
            {"type": "stdio", "name": "local", "command": server, "args": ["--flag"],
             "env": [{"name": "TOKEN", "value": "segredo"}]},
        ])
    );
    assert!(session.mcp_left_out().is_empty());
}

#[tokio::test]
async fn a_transport_the_v2_agent_does_not_announce_stays_out_with_the_reason() {
    let (bin, _) = bin_dir();
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {"mcp": {"stdio": {}}}}))
            .new_session("sess-1"),
    );
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![docs(), local("server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    let sent = &fake.params("session/new")[0]["mcpServers"];
    assert_eq!(sent.as_array().unwrap().len(), 1, "{sent}");
    assert_eq!(sent[0]["name"], "local");
    assert_eq!(
        session
            .mcp_left_out()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["o servidor MCP `docs` ficou fora da sessão: o agente não anuncia o transporte http"]
    );
}

#[tokio::test]
async fn without_mcp_capabilities_the_v2_session_goes_without_servers() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![local("/bin/server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(fake.params("session/new"), [json!({"cwd": CHECKOUT})]);
    assert_eq!(session.mcp_left_out().len(), 1);
}

#[tokio::test]
async fn a_v2_stdio_command_outside_the_path_stays_out_and_one_with_a_slash_starts_at_the_checkout()
{
    let (bin, _) = bin_dir();
    let fake = FakeAgent::new(Script::new().handshake_with(both()).new_session("sess-1"));
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![
        local("missing"),
        McpServer::Stdio {
            name: "relative".to_owned(),
            command: "bin/serve".to_owned(),
            args: Vec::new(),
            env: Vec::new(),
        },
    ]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/new")[0]["mcpServers"],
        json!([{"type": "stdio", "name": "relative", "command": "/trama-test/workspace/repo/bin/serve"}])
    );
    assert_eq!(
        session
            .mcp_left_out()
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        [
            "o servidor MCP `local` ficou fora da sessão: o comando `missing` não está no PATH do \
          agente, e o ACP v2 pede o caminho absoluto dele"
        ]
    );
}

#[tokio::test]
async fn the_path_of_the_server_env_comes_before_the_agent_path() {
    let (own, server) = bin_dir();
    let fake = FakeAgent::new(Script::new().handshake_with(both()).new_session("sess-1"));
    let agent = agent_with_path(&fake, Path::new("/nowhere")).await;
    let path = own.path().display().to_string();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![McpServer::Stdio {
        name: "own".to_owned(),
        command: "server".to_owned(),
        args: Vec::new(),
        env: vec![("PATH".to_owned(), path.clone())],
    }]);

    within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/new")[0]["mcpServers"],
        json!([{"type": "stdio", "name": "own", "command": server,
                "env": [{"name": "PATH", "value": path}]}])
    );
}

#[tokio::test]
async fn a_resumed_v2_session_carries_the_whole_set_of_servers_again() {
    let (bin, server) = bin_dir();
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(both())
            .expect("session/resume")
            .reply(json!({})),
    );
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![local("server"), docs()]);
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };

    let session = within(agent.resume_session(&setup, &binding))
        .await
        .unwrap();

    let sent = &fake.params("session/resume")[0]["mcpServers"];
    assert_eq!(sent[0]["command"], json!(server));
    assert_eq!(sent[1]["url"], "https://docs.example/mcp");
    assert!(session.mcp_left_out().is_empty());
}

#[tokio::test]
async fn a_v1_agent_gets_stdio_as_written_and_http_only_when_it_announces_it() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake_v1(),
        Script::new()
            .expect("initialize")
            .initialized_v1(json!({"mcpCapabilities": {"http": true}}))
            .new_session("s1"),
    ]);
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![local("server"), docs()]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/new")[0]["mcpServers"],
        json!([
            {"name": "local", "command": "server", "args": ["--flag"],
             "env": [{"name": "TOKEN", "value": "segredo"}]},
            {"type": "http", "name": "docs", "url": "https://docs.example/mcp", "headers": [
                {"name": "X-Zeta", "value": "1"},
                {"name": "X-Alpha", "value": "2"},
            ]},
        ])
    );
    assert!(session.mcp_left_out().is_empty());
}

#[tokio::test]
async fn a_v1_agent_without_http_gets_only_the_stdio_servers() {
    let fake = FakeAgent::v1(Script::new().handshake_v1().new_session("s1"));
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![docs(), local("server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    let sent = &fake.params("session/new")[0]["mcpServers"];
    assert_eq!(sent.as_array().unwrap().len(), 1, "{sent}");
    assert_eq!(sent[0]["name"], "local");
    assert_eq!(session.mcp_left_out().len(), 1);
}

#[tokio::test]
async fn the_session_names_the_servers_it_carries_and_the_agent_says_what_it_announces() {
    let (bin, _) = bin_dir();
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {"mcp": {"stdio": {}}}}))
            .new_session("sess-1"),
    );
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![docs(), local("server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(session.mcp_servers(), ["local"]);
    assert!(agent.announces_mcp_stdio());
    assert!(agent.resumes_sessions());
}

#[tokio::test]
async fn a_v2_agent_without_stdio_does_not_announce_it_and_its_session_carries_nothing() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![local("/bin/server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert!(!agent.announces_mcp_stdio());
    assert!(session.mcp_servers().is_empty());
}

#[tokio::test]
async fn a_resumed_session_names_the_servers_of_the_resume() {
    let (bin, _) = bin_dir();
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(both())
            .expect("session/resume")
            .reply(json!({})),
    );
    let agent = agent_with_path(&fake, bin.path()).await;
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![local("server"), docs()]);
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };

    let session = within(agent.resume_session(&setup, &binding))
        .await
        .unwrap();

    assert_eq!(session.mcp_servers(), ["local", "docs"]);
}

#[tokio::test]
async fn a_v1_agent_announces_stdio_and_does_not_resume_sessions() {
    let fake = FakeAgent::v1(Script::new().handshake_v1().new_session("s1"));
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup =
        SessionSetup::new(ThreadId::new(), CHECKOUT).mcp_servers(vec![docs(), local("server")]);

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert!(agent.announces_mcp_stdio());
    assert!(!agent.resumes_sessions());
    assert_eq!(session.mcp_servers(), ["local"]);
}
