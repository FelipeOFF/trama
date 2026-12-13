use std::path::Path;

use serde_json::{Value, json};
use trama_acp::AgentCommand;
use trama_acp::install::{Installation, Installer, allowlist};

use super::{
    FakeAgent, PLATFORM, REGISTRY, Reply, Script, TestServer, registry_with, sha256, tar_gz, within,
};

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
    let redirected = format!("{BUCKET}verified/cli_mac_arm64.tar.gz");
    server.route(&path, Reply::status(302).header("location", &redirected));
    server.route(&redirected, Reply::bytes(archive));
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
        "https://storage.googleapis.com/antigravity-public/%2e%2e%2fsomeone-else/cli_mac_arm64.tar.gz",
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

#[tokio::test]
async fn an_antigravity_download_does_not_follow_a_redirect_outside_the_bucket() {
    let server = TestServer::start().await;
    let path = format!("{BUCKET}antigravity.exe");
    let outside = "/another-bucket/antigravity.exe";
    let bytes = b"checked executable";
    server.route(
        REGISTRY,
        Reply::json(&antigravity_entry(
            "windows-x86_64",
            &server.url(&path),
            "./antigravity.exe",
            &sha256(bytes),
        )),
    );
    server.route(&path, Reply::status(302).header("location", outside));
    server.route(outside, Reply::bytes(bytes.to_vec()));
    let root = tempfile::tempdir().unwrap();
    let installer = Installer::for_agent(root.path(), allowlist::ANTIGRAVITY)
        .registry_url(server.url(REGISTRY))
        .releases_url(server.url(BUCKET))
        .platform("windows-x86_64");

    assert!(matches!(
        within(installer.install()).await,
        Err(trama_acp::install::InstallError::Download { .. })
    ));
    assert_eq!(server.paths(), [REGISTRY, &path]);
}
