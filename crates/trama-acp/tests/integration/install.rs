#![cfg(test)]

//! A instalação e a atualização do Claude Agent (G05), contra o servidor local de teste no lugar
//! do registry e das releases, e o Node.js e o npm falsos.

use crate::common;

use std::future::{Future, poll_fn};
use std::path::Path;
use std::pin::pin;
use std::task::Poll;
use std::time::Duration;

use common::install::{
    REGISTRY, RELEASES, binary, lines, node, npm, npm_package, npx, registry, sha256, tar_gz, zip,
};
use common::server::{Reply, TestServer};
use common::xprotect::known_executable;
use common::{FakeAgent, Script, within};
use serde_json::{Value, json};
use trama_acp::install::{Distribution, Installation, Installer, allowlist};
use trama_acp::{AgentCommand, StartReason};

const PLATFORM: &str = "darwin-aarch64";

#[test]
fn prune_installations_in_child() {
    if let Some(root) = std::env::var_os("TRAMA_TEST_PRUNE_ROOT") {
        Installer::new(root).prune();
    }
}

async fn prune_in_another_process(root: &Path) {
    let output = within(
        tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "install::prune_installations_in_child"])
            .env("TRAMA_TEST_PRUNE_ROOT", root)
            .output(),
    )
    .await
    .unwrap();
    assert!(output.status.success(), "{output:?}");
}

#[tokio::test]
async fn a_live_agent_keeps_its_installation_even_when_another_process_prunes() {
    let old_fake = FakeAgent::new(Script::new().handshake().new_session("held"));
    let new_fake = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    serve_binary(&server, "0.107.0", agent_zip(&old_fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);
    let old = within(installer.install()).await.unwrap();
    let old_dir = old.dir().unwrap().to_owned();
    let agent = within(old.start()).await.unwrap();
    let session = within(agent.new_session(trama_core::ThreadId::new(), root.path()))
        .await
        .unwrap();
    drop(old);
    serve_binary(&server, "0.108.0", agent_zip(&new_fake));
    let update = within(installer.update()).await.unwrap().unwrap();
    let _started = within(update.start()).await.unwrap();

    prune_in_another_process(root.path()).await;
    assert!(old_dir.exists(), "o processo vivo segura sua instalação");
    drop(agent);
    prune_in_another_process(root.path()).await;
    assert!(old_dir.exists(), "a sessão também mantém o processo vivo");
    drop(session);
    // O lease sai com o último dono do processo do agente, e as tarefas da sessão o soltam
    // depois do `drop`.
    eventually_pruned(
        || prune_in_another_process(root.path()),
        || !old_dir.exists(),
    )
    .await;
}

/// Repete o prune até `done` valer, sem passar da paciência. O prune é de melhor esforço: ele
/// pula, sem erro, a instalação que alguém ainda segura naquele instante.
async fn eventually_pruned<F: Future<Output = ()>>(
    mut prune: impl FnMut() -> F,
    done: impl Fn() -> bool,
) {
    let started = std::time::Instant::now();
    loop {
        prune().await;
        if done() {
            return;
        }
        assert!(
            started.elapsed() < common::PATIENCE,
            "o prune não apagou a instalação anterior"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn installer(server: &TestServer, root: &Path) -> Installer {
    Installer::new(root)
        .registry_url(server.url(REGISTRY))
        .releases_url(server.url(RELEASES))
        .platform(PLATFORM)
}

#[tokio::test]
async fn concurrent_installers_share_one_installation() {
    let fake = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let first = installer(&server, root.path());
    let second = installer(&server, root.path());

    let (a, b) = within(async { tokio::join!(first.install(), second.install()) }).await;
    let (a, b) = (a.unwrap(), b.unwrap());
    assert_eq!(a.dir(), b.dir());
    assert_eq!(installations(root.path()).len(), 1);
    assert_eq!(server.paths(), [REGISTRY.to_owned(), archive_path]);
    let _agent = within(a.start()).await.unwrap();
}

#[tokio::test]
async fn a_late_rollback_preserves_a_newer_installation() {
    let fake = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);
    let _original = within(installer.install()).await.unwrap();
    serve_binary(&server, "0.108.0", agent_zip(&fake));
    let older = within(installer.update()).await.unwrap().unwrap();
    serve_binary(&server, "0.109.0", agent_zip(&fake));
    let newer = within(installer.update()).await.unwrap().unwrap();

    within(older.roll_back()).await.unwrap();
    assert_eq!(installer.current().unwrap().dir(), newer.current().dir());
}

/// O caminho de um arquivo de release no servidor de teste.
fn release(version: &str, file: &str) -> String {
    format!("{RELEASES}v{version}/{file}")
}

#[tokio::test]
async fn an_installed_adapter_is_available_while_another_operation_holds_the_install_lock() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new(Script::new().handshake());
    serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path());
    let installed = within(installer.install()).await.unwrap();
    let lock = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(root.path().join("claude-acp/.install.lock"))
        .unwrap();
    lock.lock().unwrap();

    let mut reuse = pin!(installer.install());
    let Poll::Ready(Ok(current)) = poll_fn(|cx| Poll::Ready(reuse.as_mut().poll(cx))).await else {
        panic!("an installed adapter must be available without waiting for an update");
    };
    assert_eq!(current.dir(), installed.dir());
}

/// Serve no servidor o registry com o binário `archive` da versão e o arquivo dele.
fn serve_binary(server: &TestServer, version: &str, archive: Vec<u8>) -> String {
    let path = release(version, "claude-agent-acp-darwin-arm64.zip");
    let distribution = json!({
        "binary": binary(PLATFORM, &server.url(&path), "./claude-agent-acp", &sha256(&archive)),
        "npx": npx(version),
    });
    server.route(REGISTRY, Reply::json(&registry(version, distribution)));
    server.route(&path, Reply::bytes(archive));
    path
}

/// Um arquivo de release cujo `claude-agent-acp` sobe o agente falso.
fn agent_zip(fake: &FakeAgent) -> Vec<u8> {
    zip(&[
        ("claude-agent-acp", fake.launcher().as_bytes(), 0o755),
        ("claude", b"#!/bin/sh\n", 0o755),
    ])
}

fn installations(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join("claude-acp"))
        .map(|entries| {
            entries
                .flatten()
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .filter(|name| name.starts_with("agent-"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

fn name(dir: &Path) -> String {
    dir.file_name().unwrap().to_string_lossy().into_owned()
}

fn pointer(root: &Path) -> String {
    std::fs::read_to_string(root.join("claude-acp/cached-installation")).unwrap()
}

#[tokio::test]
async fn the_release_binary_for_the_platform_is_installed_checked_by_sha256_and_starts() {
    let fake = FakeAgent::new(Script::new().handshake());
    let archive = agent_zip(&fake);
    let integrity = sha256(&archive);
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", archive);
    let root = tempfile::tempdir().unwrap();

    let installation = within(installer(&server, root.path()).install())
        .await
        .unwrap();
    let _agent = within(installation.start()).await.unwrap();

    let dir = installation.dir().unwrap().to_owned();
    assert_eq!(installation.distribution(), Distribution::Binary);
    assert_eq!(installation.version(), Some("0.107.0"));
    assert_eq!(dir.parent().unwrap(), root.path().join("claude-acp"));
    assert_eq!(
        installation.command(),
        &AgentCommand::new(dir.join("claude-agent-acp")).claude_agent()
    );
    assert_eq!(fake.params("initialize").len(), 1);
    assert_eq!(server.paths(), [REGISTRY.to_owned(), archive_path.clone()]);
    assert_eq!(pointer(root.path()), name(&dir));
    assert!(
        dir.join("claude").is_file(),
        "o resto do arquivo também fica"
    );
    assert!(!dir.join(".download").exists());
    let record: Value =
        serde_json::from_slice(&std::fs::read(dir.join("installation.json")).unwrap()).unwrap();
    assert_eq!(
        record,
        json!({
            "agent_id": "claude-acp",
            "distribution": "binary",
            "package": server.url(&archive_path),
            "version": "0.107.0",
            "integrity": format!("sha256-{integrity}"),
            "program": dir.join("claude-agent-acp"),
            "args": [],
        })
    );
}

#[tokio::test]
async fn a_tar_gz_release_is_installed_once_and_then_remembered_without_the_network() {
    let fake = FakeAgent::new(Script::new().handshake());
    let archive = tar_gz(&[("claude-agent-acp", fake.launcher().as_bytes(), 0o755)]);
    let server = TestServer::start().await;
    let path = release("0.107.0", "claude-agent-acp-linux-x64.tar.gz");
    let distribution = json!({"binary": binary("linux-x86_64", &server.url(&path), "claude-agent-acp", &sha256(&archive))});
    server.route(REGISTRY, Reply::json(&registry("0.107.0", distribution)));
    server.route(&path, Reply::bytes(archive));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).platform("linux-x86_64");

    let first = within(installer.install()).await.unwrap();
    let again = within(installer.install()).await.unwrap();
    let _agent = within(again.start()).await.unwrap();

    assert_eq!(again.dir(), first.dir());
    assert_eq!(server.paths(), [REGISTRY.to_owned(), path]);
    assert_eq!(fake.params("initialize").len(), 1);
}

#[tokio::test]
async fn the_registry_is_asked_again_with_its_etag_and_a_304_keeps_the_cached_copy() {
    let fake = FakeAgent::new(Script::new());
    let archive = agent_zip(&fake);
    let server = TestServer::start().await;
    let path = release("0.107.0", "claude-agent-acp-darwin-arm64.zip");
    let distribution = json!({
        "binary": binary(PLATFORM, &server.url(&path), "./claude-agent-acp", &sha256(&archive)),
    });
    server.route(
        REGISTRY,
        Reply::json(&registry("0.107.0", distribution)).header("etag", "W/\"v1\""),
    );
    server.route(REGISTRY, Reply::status(304));
    server.route(&path, Reply::bytes(archive));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);

    within(installer.install()).await.unwrap();
    let update = within(installer.update()).await.unwrap();

    assert!(update.is_none(), "o registry guardado tem a mesma versão");
    let asked: Vec<Option<String>> = server
        .requests()
        .into_iter()
        .filter(|request| request.path == REGISTRY)
        .map(|request| request.header("if-none-match").map(str::to_owned))
        .collect();
    assert_eq!(asked, [None, Some("W/\"v1\"".to_owned())]);
    let cached: Value =
        serde_json::from_slice(&std::fs::read(root.path().join("registry.json")).unwrap()).unwrap();
    assert_eq!(cached["etag"], "W/\"v1\"");
    assert_eq!(cached["registry"]["agents"][1]["version"], "0.107.0");
}

#[tokio::test]
async fn an_http_error_is_not_accepted_as_registry_json() {
    let server = TestServer::start().await;
    let mut failure = Reply::json(&json!({"agents": []}));
    failure.status = 503;
    server.route(REGISTRY, failure);
    let root = tempfile::tempdir().unwrap();

    let error = within(installer(&server, root.path()).install())
        .await
        .unwrap_err();
    let trama_acp::install::InstallError::Registry { url, reason } = error else {
        panic!("expected a registry error, got {error:?}");
    };
    assert_eq!(url, server.url(REGISTRY));
    assert_eq!(reason, "HTTP 503");
    assert_eq!(server.paths(), [REGISTRY]);
    assert!(!root.path().join("registry.json").exists());
    assert!(!root.path().join("claude-acp/cached-installation").exists());
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_last_successful_registry() {
    let fake = FakeAgent::new(Script::new());
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);
    let installed = within(installer.install()).await.unwrap();
    let cached = std::fs::read(root.path().join("registry.json")).unwrap();
    let mut failure = Reply::json(&json!({"agents": []}));
    failure.status = 503;
    server.route(REGISTRY, failure);

    assert!(within(installer.update()).await.unwrap().is_none());
    assert_eq!(installer.current().unwrap().dir(), installed.dir());
    assert_eq!(
        std::fs::read(root.path().join("registry.json")).unwrap(),
        cached
    );
    assert_eq!(
        server.paths(),
        [REGISTRY.to_owned(), archive_path, REGISTRY.to_owned()]
    );
}

#[tokio::test]
async fn an_archive_with_another_sha256_is_refused_and_nothing_is_installed() {
    let server = TestServer::start().await;
    let path = release("0.107.0", "claude-agent-acp-darwin-arm64.zip");
    let expected = sha256(b"o arquivo que o registry conhece");
    let archive = zip(&[("claude-agent-acp", b"#!/bin/sh\n", 0o755)]);
    let got = sha256(&archive);
    let distribution = json!({
        "binary": binary(PLATFORM, &server.url(&path), "./claude-agent-acp", &expected),
    });
    server.route(REGISTRY, Reply::json(&registry("0.107.0", distribution)));
    server.route(&path, Reply::bytes(archive));
    let root = tempfile::tempdir().unwrap();

    let refused = within(installer(&server, root.path()).install())
        .await
        .unwrap_err();

    assert_eq!(
        refused.to_string(),
        format!(
            "the SHA-256 of the downloaded Claude Agent doesn't match. Expected: {expected}, got: {got}"
        )
    );
    assert_eq!(installations(root.path()), Vec::<String>::new());
    assert!(!root.path().join("claude-acp/cached-installation").exists());
}

/// Uma entrada do registry fora da política e a recusa que ela recebe, montadas com o endereço do
/// servidor.
type Case = fn(&TestServer) -> (Value, String);

fn hash() -> String {
    sha256(b"x")
}

fn zip_url(server: &TestServer) -> String {
    server.url(&release("0.107.0", "agent.zip"))
}

#[tokio::test]
async fn a_registry_entry_outside_the_policy_is_refused_with_the_reason_before_any_download() {
    let cases: [Case; 9] = [
        |_| {
            (
                json!({"version": "1.0.0", "agents": [{"id": "other-acp", "version": "1.0.0"}]}),
                "the ACP registry doesn't list the agent `claude-acp`".to_owned(),
            )
        },
        |_| {
            (
                registry("0.99.9", json!({"npx": npx("0.99.9")})),
                "the registry lists Claude Agent 0.99.9, but Trama needs 0.100.0 or newer"
                    .to_owned(),
            )
        },
        |_| {
            (
            registry("0.107.0", json!({"npx": {"package": "@someone/claude-agent-acp@0.107.0"}})),
            "Claude Agent must come from the npm package `@agentclientprotocol/claude-agent-acp`, not `@someone/claude-agent-acp`".to_owned(),
        )
        },
        |server| {
            (
            registry("0.107.0", json!({"binary": binary("linux-x86_64", &zip_url(server), "a", &hash())})),
            "Claude Agent 0.107.0 has no binary for this platform (darwin-aarch64) and no npm distribution".to_owned(),
        )
        },
        |server| {
            (
                registry(
                    "0.107.0",
                    json!({"binary": binary(PLATFORM, "https://example.com/releases/agent.zip", "a", &hash())}),
                ),
                format!(
                    "the Claude Agent binary must come from {}, not from https://example.com/releases/agent.zip",
                    server.url(RELEASES)
                ),
            )
        },
        |server| {
            let url = server.url(&release("0.107.0", "agent.msi"));
            (
                registry(
                    "0.107.0",
                    json!({"binary": binary(PLATFORM, &url, "a", &hash())}),
                ),
                format!(
                    "the Claude Agent binary must come as a .tar.gz, a .zip or an .exe, not as {url}"
                ),
            )
        },
        |server| {
            (
            registry("0.107.0", json!({"binary": binary(PLATFORM, &zip_url(server), "/usr/bin/claude-agent-acp", &hash())})),
            "the Claude Agent command must be a relative path inside the archive, not `/usr/bin/claude-agent-acp`".to_owned(),
        )
        },
        |server| {
            (
            registry("0.107.0", json!({"binary": binary(PLATFORM, &zip_url(server), "../claude-agent-acp", &hash())})),
            "the Claude Agent command must be a relative path inside the archive, not `../claude-agent-acp`".to_owned(),
        )
        },
        |server| {
            (
                registry(
                    "0.107.0",
                    json!({"binary": binary(PLATFORM, &zip_url(server), "a", "ABC123")}),
                ),
                "the SHA-256 the registry gives for Claude Agent is not valid: `ABC123`".to_owned(),
            )
        },
    ];

    for (index, case) in cases.into_iter().enumerate() {
        let server = TestServer::start().await;
        let (entry, message) = case(&server);
        server.route(REGISTRY, Reply::json(&entry));
        let root = tempfile::tempdir().unwrap();

        let refused = within(installer(&server, root.path()).install())
            .await
            .unwrap_err();

        assert_eq!(refused.to_string(), message, "caso {index}");
        assert_eq!(server.paths(), [REGISTRY], "caso {index}: nada é baixado");
        assert_eq!(installations(root.path()), Vec::<String>::new());
    }
}

#[tokio::test]
async fn without_a_binary_npm_installs_the_exact_package_with_the_login_shell_node_and_its_own_cache()
 {
    let fake = FakeAgent::new(Script::new().handshake());
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    let node = node(&bin, "v22.11.0");
    npm(&bin, &fake.launcher());
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry("0.107.0", json!({"npx": npx("0.107.0")}))),
    );
    let root = tempfile::tempdir().unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());

    let installation = within(
        installer(&server, root.path())
            .environment([("PATH", path.as_str()), ("HOME", "/Users/pessoa")])
            .install(),
    )
    .await
    .unwrap();
    let _agent = within(installation.start()).await.unwrap();

    let dir = installation.dir().unwrap().to_owned();
    let script = dir.join("node_modules/@agentclientprotocol/claude-agent-acp/dist/index.js");
    assert_eq!(installation.distribution(), Distribution::Npm);
    assert_eq!(installation.version(), Some("0.107.0"));
    assert_eq!(
        installation.command(),
        &AgentCommand::new(&node)
            .arg(&script)
            .env("PATH", &path)
            .env("HOME", "/Users/pessoa")
            .claude_agent(),
        "o agente sobe com o ambiente do instalador"
    );
    assert_eq!(fake.params("initialize").len(), 1);
    assert_eq!(
        lines(&bin.join("npm.args")),
        [
            "install".to_owned(),
            "--prefix".to_owned(),
            dir.display().to_string(),
            "--cache".to_owned(),
            root.path().join("npm-cache").display().to_string(),
            "--no-audit".to_owned(),
            "--no-fund".to_owned(),
            "--no-update-notifier".to_owned(),
            "@agentclientprotocol/claude-agent-acp@0.107.0".to_owned(),
        ]
    );
    let env = lines(&bin.join("npm.env"));
    assert!(env.contains(&"HOME=/Users/pessoa".to_owned()), "{env:?}");
    assert!(
        env.contains(&format!("PATH={}:{path}", bin.display())),
        "o Node.js escolhido vem à frente no PATH: {env:?}"
    );
    assert!(std::env::var_os("CARGO_PKG_NAME").is_some());
    assert!(
        !env.iter().any(|var| var.starts_with("CARGO")),
        "o ambiente do teste não vaza para o npm: {env:?}"
    );
}

#[tokio::test]
async fn a_scoped_npm_package_without_a_version_uses_the_registry_version() {
    let fake = FakeAgent::new(Script::new().handshake());
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    node(&bin, "v22.11.0");
    npm(&bin, &fake.launcher());
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry(
            "0.107.0",
            json!({"npx": {"package": "@agentclientprotocol/claude-agent-acp"}}),
        )),
    );
    let root = tempfile::tempdir().unwrap();
    let path = format!("{}:/usr/bin:/bin", bin.display());
    let installation = within(
        installer(&server, root.path())
            .environment([("PATH", path.as_str())])
            .install(),
    )
    .await
    .unwrap();

    assert_eq!(installation.distribution(), Distribution::Npm);
    assert_eq!(installation.version(), Some("0.107.0"));
    assert_eq!(
        lines(&bin.join("npm.args")).last().map(String::as_str),
        Some("@agentclientprotocol/claude-agent-acp@0.107.0")
    );
    let _agent = within(installation.start()).await.unwrap();
    assert_eq!(fake.params("initialize").len(), 1);
}

#[tokio::test]
async fn a_node_older_than_22_is_refused_before_npm_runs() {
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    let node = node(&bin, "v20.11.1");
    npm(&bin, "");
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry("0.107.0", json!({"npx": npx("0.107.0")}))),
    );
    let root = tempfile::tempdir().unwrap();

    let refused = within(installer(&server, root.path()).node(&node).install())
        .await
        .unwrap_err();

    assert_eq!(
        refused.to_string(),
        format!(
            "the Node.js at `{}` is too old: it is v20.11.1, and Claude Agent needs 22 or newer",
            node.display()
        )
    );
    assert!(!bin.join("npm.args").exists(), "o npm não rodou");
    assert_eq!(installations(root.path()), Vec::<String>::new());
}

#[tokio::test]
async fn a_node_that_does_not_run_or_is_missing_is_refused_with_the_reason() {
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry("0.107.0", json!({"npx": npx("0.107.0")}))),
    );
    let root = tempfile::tempdir().unwrap();
    let empty = tempfile::tempdir().unwrap();

    let not_running = within(
        installer(&server, root.path())
            .node("/trama-test/missing/node")
            .install(),
    )
    .await
    .unwrap_err()
    .to_string();
    let missing = within(
        installer(&server, root.path())
            .environment([("PATH", empty.path())])
            .install(),
    )
    .await
    .unwrap_err()
    .to_string();

    assert!(
        not_running.starts_with("couldn't run the Node.js at `/trama-test/missing/node`: "),
        "{not_running}"
    );
    assert_eq!(
        missing,
        "there is no Node.js on the login shell PATH, and Claude Agent from npm needs Node.js 22 or newer"
    );
}

#[tokio::test]
async fn an_override_must_report_at_least_the_minimum_version_when_it_starts() {
    let initialize = |version: &str| {
        Script::new().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "@agentclientprotocol/claude-agent-acp", "version": version},
            "capabilities": {"session": {}},
        }))
    };
    let old = FakeAgent::new(initialize("0.99.0"));
    let recent = FakeAgent::new(initialize("0.100.0"));
    let old_path = old.known_launcher();
    let recent_path = recent.known_launcher();

    let refused = within(
        Installation::from_override(old_path.as_os_str())
            .unwrap()
            .start(),
    )
    .await
    .unwrap_err();
    let installation = Installation::from_override(recent_path.as_os_str()).unwrap();
    let agent = within(installation.start()).await.unwrap();

    assert_eq!(
        refused.to_string(),
        "o adaptador ACP informa a versão 0.99.0, e o Trama precisa da 0.100.0 ou mais: instale o claude-agent-acp 0.100.0 ou mais pelo seu gerenciador de pacotes"
    );
    assert_eq!(installation.distribution(), Distribution::Override);
    assert_eq!(installation.version(), None);
    assert_eq!(installation.dir(), None);
    assert_eq!(installation.command().program, recent_path);
    assert_eq!(agent.version(), "0.100.0");
}

#[tokio::test]
async fn an_update_goes_to_a_new_directory_and_keeps_the_previous_one_while_it_is_held() {
    let old_agent = FakeAgent::new(Script::new());
    let new_agent = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    serve_binary(&server, "0.107.0", agent_zip(&old_agent));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);
    let old = within(installer.install()).await.unwrap();
    let new_path = release("0.108.0", "claude-agent-acp-darwin-arm64.zip");
    let new_archive = agent_zip(&new_agent);
    let distribution = json!({
        "binary": binary(PLATFORM, &server.url(&new_path), "./claude-agent-acp", &sha256(&new_archive)),
    });
    server.route(REGISTRY, Reply::json(&registry("0.108.0", distribution)));
    server.route(&new_path, Reply::bytes(new_archive));

    let update = within(installer.update())
        .await
        .unwrap()
        .expect("há versão nova");
    let old_dir = old.dir().unwrap().to_owned();
    let new_dir = update.current().dir().unwrap().to_owned();
    assert_eq!(update.previous().dir(), Some(old_dir.as_path()));
    assert_eq!(update.current().version(), Some("0.108.0"));
    assert_ne!(new_dir, old_dir);
    assert_eq!(pointer(root.path()), name(&new_dir));
    assert!(old_dir.exists(), "a anterior fica enquanto alguém a segura");

    let started = within(update.start()).await.unwrap();
    assert!(started.failed_update.is_none());
    assert_eq!(started.agent.start_reason(), StartReason::Update);
    assert_eq!(started.installation.version(), Some("0.108.0"));
    assert_eq!(new_agent.params("initialize").len(), 1);

    drop(old);
    eventually_pruned(
        || async { installer.prune() },
        || installations(root.path()) == [name(&new_dir)],
    )
    .await;
}

#[tokio::test]
async fn an_update_that_does_not_start_goes_back_to_the_previous_installation() {
    let old_agent = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    serve_binary(&server, "0.107.0", agent_zip(&old_agent));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::ZERO);
    let old_dir = within(installer.install())
        .await
        .unwrap()
        .dir()
        .unwrap()
        .to_owned();
    let broken = zip(&[("claude-agent-acp", b"#!/bin/sh\nexit 1\n", 0o755)]);
    let new_path = release("0.108.0", "claude-agent-acp-darwin-arm64.zip");
    let distribution = json!({
        "binary": binary(PLATFORM, &server.url(&new_path), "./claude-agent-acp", &sha256(&broken)),
    });
    server.route(REGISTRY, Reply::json(&registry("0.108.0", distribution)));
    server.route(&new_path, Reply::bytes(broken));

    let update = within(installer.update())
        .await
        .unwrap()
        .expect("há versão nova");
    let started = within(update.start()).await.unwrap();

    assert_eq!(
        started.failed_update.map(|error| error.to_string()),
        Some("a conexão com o agente caiu antes de ele responder ao `initialize`".to_owned())
    );
    assert_eq!(started.installation.version(), Some("0.107.0"));
    assert_eq!(started.agent.start_reason(), StartReason::UpdateFailed);
    assert_eq!(started.installation.dir(), Some(old_dir.as_path()));
    assert_eq!(old_agent.params("initialize").len(), 1);
    assert_eq!(pointer(root.path()), name(&old_dir));
    assert_eq!(installations(root.path()), [name(&old_dir)]);
}

#[tokio::test]
async fn the_update_waits_for_the_check_interval_before_asking_the_registry_again() {
    let fake = FakeAgent::new(Script::new());
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path()).check_every(Duration::from_secs(3600));

    let before_install = within(installer.update()).await.unwrap();
    within(installer.install()).await.unwrap();
    let right_after = within(installer.update()).await.unwrap();

    assert!(
        before_install.is_none(),
        "sem instalação, não há o que atualizar"
    );
    assert!(right_after.is_none());
    assert_eq!(server.paths(), [REGISTRY.to_owned(), archive_path]);
    let check: Value = serde_json::from_slice(
        &std::fs::read(root.path().join("claude-acp/update-check.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(check["registry_version"], "0.107.0");
}

#[tokio::test]
async fn the_default_update_interval_is_one_hour() {
    let fake = FakeAgent::new(Script::new());
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = installer(&server, root.path());
    within(installer.install()).await.unwrap();

    let check_path = root.path().join("claude-acp/update-check.json");
    for elapsed in [1800, 3600] {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        std::fs::write(
            &check_path,
            serde_json::to_vec(&json!({
                "registry_version": "0.107.0",
                "checked_at": now - elapsed,
            }))
            .unwrap(),
        )
        .unwrap();
        assert!(within(installer.update()).await.unwrap().is_none());
        let mut expected = vec![REGISTRY.to_owned(), archive_path.clone()];
        if elapsed == 3600 {
            expected.push(REGISTRY.to_owned());
        }
        assert_eq!(server.paths(), expected, "elapsed={elapsed}");
    }
}

#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
#[tokio::test]
async fn the_native_platform_selects_the_binary_without_an_override() {
    let fake = FakeAgent::new(Script::new().handshake());
    let server = TestServer::start().await;
    let archive_path = serve_binary(&server, "0.107.0", agent_zip(&fake));
    let root = tempfile::tempdir().unwrap();
    let installer = Installer::new(root.path())
        .registry_url(server.url(REGISTRY))
        .releases_url(server.url(RELEASES));

    let installation = within(installer.install()).await.unwrap();
    assert_eq!(installation.distribution(), Distribution::Binary);
    assert_eq!(server.paths(), [REGISTRY.to_owned(), archive_path]);
    let _agent = within(installation.start()).await.unwrap();
}

#[tokio::test]
async fn npm_failure_keeps_the_exit_status_without_exposing_its_output() {
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry("0.107.0", json!({"npx": npx("0.107.0")}))),
    );
    let root = tempfile::tempdir().unwrap();
    let tools = tempfile::tempdir().unwrap();
    let node = node(tools.path(), "v22.0.0");
    known_executable(
        &tools.path().join("npm"),
        "#!/bin/sh\nprintf '%s' \"$PRIVATE_SETTING\" >&2\nexit 17\n",
    );

    let error = within(
        installer(&server, root.path())
            .node(&node)
            .environment([("PRIVATE_SETTING", "fixture-private-diagnostic")])
            .install(),
    )
    .await
    .unwrap_err();

    assert_eq!(
        error.to_string(),
        "npm didn't install Claude Agent (exit status: 17)"
    );
    assert_eq!(installations(root.path()), Vec::<String>::new());
    assert!(!root.path().join("claude-acp/cached-installation").exists());
}

/// O registry com uma só entrada, `entry`, de outro agente da allowlist.
fn registry_with(entry: Value) -> Value {
    json!({"version": "1.0.0", "agents": [entry]})
}

#[tokio::test]
async fn another_known_agent_installs_its_registry_binary_in_its_own_folder_with_the_registry_arguments()
 {
    let fake = FakeAgent::new(Script::new().handshake());
    let archive = zip(&[("agy_acp_server.par", fake.launcher().as_bytes(), 0o755)]);
    let server = TestServer::start().await;
    let path = format!("{RELEASES}agy-acp-server-1.5.2-darwin-arm64.zip");
    server.route(
        REGISTRY,
        Reply::json(&registry_with(json!({
            "id": "antigravity-acp",
            "version": "1.5.2",
            "distribution": {"binary": {PLATFORM: {
                "archive": server.url(&path),
                "cmd": "./agy_acp_server.par",
                "args": ["--stdio"],
                "sha256": sha256(&archive),
            }}},
        }))),
    );
    server.route(&path, Reply::bytes(archive));
    let root = tempfile::tempdir().unwrap();
    let installer = Installer::for_agent(root.path(), allowlist::ANTIGRAVITY)
        .registry_url(server.url(REGISTRY))
        .releases_url(server.url(RELEASES))
        .platform(PLATFORM);

    let installation = within(installer.install()).await.unwrap();
    let _agent = within(installation.start()).await.unwrap();

    let dir = installation.dir().unwrap().to_owned();
    assert_eq!(dir.parent().unwrap(), root.path().join("antigravity-acp"));
    assert_eq!(installation.version(), Some("1.5.2"));
    assert_eq!(
        installation.command(),
        &AgentCommand::new(dir.join("agy_acp_server.par")).arg("--stdio"),
        "sem o _meta do Claude Agent e com os argumentos do registry"
    );
    assert_eq!(fake.params("initialize").len(), 1);
    let remembered = installer.current().unwrap();
    assert_eq!(remembered.dir(), Some(dir.as_path()));
    assert_eq!(remembered.command(), installation.command());
    assert!(
        Installer::new(root.path()).current().is_none(),
        "a instalação de outro agente não é a do Claude Agent"
    );
}

#[tokio::test]
async fn an_npm_agent_starts_with_the_bin_its_policy_names_and_the_registry_arguments() {
    let fake = FakeAgent::new(Script::new().handshake());
    let tools = tempfile::tempdir().unwrap();
    let bin = tools.path().join("bin");
    let node = node(&bin, "v22.11.0");
    npm_package(
        &bin,
        &fake.launcher(),
        "@google/gemini-cli",
        &[("another", "dist/another.js"), ("gemini", "dist/gemini.js")],
    );
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry_with(json!({
            "id": "gemini",
            "version": "0.72.1",
            "distribution": {"npx": {"package": "@google/gemini-cli@0.72.1", "args": ["--acp"]}},
        }))),
    );
    let root = tempfile::tempdir().unwrap();
    let installation = within(
        Installer::for_agent(root.path(), allowlist::GEMINI)
            .registry_url(server.url(REGISTRY))
            .platform(PLATFORM)
            .node(&node)
            .environment([("PATH", "/usr/bin:/bin")])
            .install(),
    )
    .await
    .unwrap();

    let dir = installation.dir().unwrap().to_owned();
    assert_eq!(installation.distribution(), Distribution::Npm);
    assert_eq!(
        lines(&bin.join("npm.args")).last().map(String::as_str),
        Some("@google/gemini-cli@0.72.1")
    );
    let script = dir.join("node_modules/@google/gemini-cli/dist/gemini.js");
    assert_eq!(
        installation.command(),
        &AgentCommand::new(&node)
            .arg(&script)
            .arg("--acp")
            .envs([("PATH", "/usr/bin:/bin")])
    );
    let _agent = within(installation.start()).await.unwrap();
    assert_eq!(fake.params("initialize").len(), 1);
}

#[tokio::test]
async fn another_agent_is_refused_by_its_own_policy_with_its_name() {
    let server = TestServer::start().await;
    server.route(
        REGISTRY,
        Reply::json(&registry_with(json!({
            "id": "codex-acp",
            "version": "2.13.0",
            "distribution": {"npx": {"package": "@someone/codex-acp@2.13.0"}},
        }))),
    );
    let root = tempfile::tempdir().unwrap();

    let refused = within(
        Installer::for_agent(root.path(), allowlist::CODEX)
            .registry_url(server.url(REGISTRY))
            .platform(PLATFORM)
            .install(),
    )
    .await
    .unwrap_err();

    assert_eq!(
        refused.to_string(),
        "Codex must come from the npm package `@agentclientprotocol/codex-acp`, not `@someone/codex-acp`"
    );
    let missing = within(
        Installer::for_agent(root.path(), allowlist::KIMI_CODE)
            .registry_url(server.url(REGISTRY))
            .install(),
    )
    .await
    .unwrap_err();
    assert_eq!(
        missing.to_string(),
        "the ACP registry doesn't list the agent `kimi-code`"
    );
}

/// Where the test server keeps Google's public bucket of the Antigravity CLI (#237).
const BUCKET: &str = "/antigravity-public/";

/// The `antigravity-acp` entry of the registry as of 1.5.29, with one platform.
fn antigravity_entry(platform: &str, archive: &str, cmd: &str, sha256: &str) -> Value {
    registry_with(json!({
        "id": "antigravity-acp",
        "version": "1.5.29",
        "distribution": {"binary": {platform: {
            "archive": archive,
            "cmd": cmd,
            "sha256": sha256,
            "args": ["acp", "--process-per-session"],
        }}},
    }))
}

/// Installs Antigravity from the test server's bucket, starts it, and gives the installation.
async fn install_antigravity(server: &TestServer, platform: &str, root: &Path) -> Installation {
    let installer = Installer::for_agent(root, allowlist::ANTIGRAVITY)
        .registry_url(server.url(REGISTRY))
        .releases_url(server.url(BUCKET))
        .platform(platform);
    within(installer.install()).await.unwrap()
}

#[tokio::test]
async fn antigravity_from_the_bucket_unpacks_its_tar_gz_and_starts_with_the_registry_arguments() {
    let fake = FakeAgent::new(Script::new().handshake());
    let archive = tar_gz(&[("antigravity", fake.launcher().as_bytes(), 0o755)]);
    let server = TestServer::start().await;
    let path =
        format!("{BUCKET}antigravity-cli/1.5.29-4984632496750592/darwin-arm/cli_mac_arm64.tar.gz");
    let entry = antigravity_entry(
        PLATFORM,
        &server.url(&path),
        "./antigravity",
        &sha256(&archive),
    );
    server.route(REGISTRY, Reply::json(&entry));
    server.route(&path, Reply::bytes(archive));
    let root = tempfile::tempdir().unwrap();

    let installation = install_antigravity(&server, PLATFORM, root.path()).await;
    let _agent = within(installation.start()).await.unwrap();

    let dir = installation.dir().unwrap();
    assert_eq!(
        installation.command(),
        &AgentCommand::new(dir.join("antigravity"))
            .arg("acp")
            .arg("--process-per-session")
    );
    assert_eq!(fake.params("initialize").len(), 1);
}

#[tokio::test]
async fn a_loose_exe_from_the_bucket_is_kept_as_the_command_once_its_hash_matches() {
    let fake = FakeAgent::new(Script::new().handshake());
    let program = fake.launcher().into_bytes();
    let server = TestServer::start().await;
    let path =
        format!("{BUCKET}antigravity-cli/1.5.29-4984632496750592/windows-x64/cli_windows_x64.exe");
    let url = server.url(&path);
    server.route(
        REGISTRY,
        Reply::json(&antigravity_entry(
            "windows-x86_64",
            &url,
            "./cli_windows_x64.exe",
            &sha256(&program),
        )),
    );
    server.route(&path, Reply::bytes(program));
    let root = tempfile::tempdir().unwrap();

    let installation = install_antigravity(&server, "windows-x86_64", root.path()).await;
    let _agent = within(installation.start()).await.unwrap();

    let dir = installation.dir().unwrap();
    assert_eq!(
        installation.command(),
        &AgentCommand::new(dir.join("cli_windows_x64.exe"))
            .arg("acp")
            .arg("--process-per-session")
    );
    assert!(!dir.join(".download").exists());

    let other = tempfile::tempdir().unwrap();
    server.route(
        REGISTRY,
        Reply::json(&antigravity_entry(
            "windows-x86_64",
            &url,
            "./cli_windows_x64.exe",
            &sha256(b"x"),
        )),
    );
    let refused = within(
        Installer::for_agent(other.path(), allowlist::ANTIGRAVITY)
            .registry_url(server.url(REGISTRY))
            .releases_url(server.url(BUCKET))
            .platform("windows-x86_64")
            .install(),
    )
    .await
    .unwrap_err();
    assert!(
        refused
            .to_string()
            .starts_with("the SHA-256 of the downloaded Google Antigravity doesn't match"),
        "{refused}"
    );
}

#[tokio::test]
async fn antigravity_only_comes_from_google_s_public_bucket_and_not_from_another_one_in_the_same_host()
 {
    let server = TestServer::start().await;
    let root = tempfile::tempdir().unwrap();
    for archive in [
        "https://storage.googleapis.com/someone-else/antigravity-cli/1.5.29/darwin-arm/cli_mac_arm64.tar.gz",
        "https://storage.googleapis.com/antigravity-public/../someone-else/cli_mac_arm64.tar.gz",
        "https://storage.googleapis.com/antigravity-public/%2e%2e/someone-else/cli_mac_arm64.tar.gz",
        "https://storage.googleapis.com/antigravity-public-copy/cli_mac_arm64.tar.gz",
    ] {
        server.route(
            REGISTRY,
            Reply::json(&antigravity_entry(
                PLATFORM,
                archive,
                "./antigravity",
                &sha256(b"x"),
            )),
        );
        let installer = Installer::for_agent(root.path(), allowlist::ANTIGRAVITY)
            .registry_url(server.url(REGISTRY))
            .platform(PLATFORM);

        let refused = within(installer.install()).await.unwrap_err();

        assert_eq!(
            refused.to_string(),
            format!(
                "the Google Antigravity binary must come from \
                 https://storage.googleapis.com/antigravity-public/ or \
                 https://dl.google.com/agy-extensions/releases/, not from {archive}"
            )
        );
    }
}
