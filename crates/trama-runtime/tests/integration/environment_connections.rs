//! A conexão com os ambientes pela API do runtime (J06, J09, J10, J28, J29, J31): o `initialize`
//! com a redação e o `env` do ambiente, uma sessão por processo, a mestra reaproveitada por outro
//! runtime sem autenticar de novo, o que fecha a mestra, a chave do host comparada com a aceita e
//! o binário que falta. Os `ssh`, `docker` e `ssh-agent` falsos estão no `PATH` do runtime, e o
//! `trama-remote` roda como processo local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::sync::Arc;

use common::fakes::{self, Fakes, HOST_KEY, OTHER_HOST_KEY};
use common::{Env, TestServer};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_runtime::environments::{
    Acceptance, EnvironmentName, EnvironmentSecret, HostKey, REMOTE_VERSION,
};
use trama_runtime::secrets::SecretName;
use trama_runtime::{Options, RuntimeError};

const PRIVATE_KEY: &str = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAAchave-do-runtime\n-----END OPENSSH PRIVATE KEY-----\n";

/// Um runtime com os falsos no `PATH` e o `trama-remote` compilado como binário do ambiente.
struct Scene {
    env: Env,
    fakes: Fakes,
    server: TestServer,
    _dir: TempDir,
}

fn adjust(fakes: &Fakes) -> impl FnOnce(Options) -> Options + use<> {
    let path = fakes.path().into_string().unwrap();
    move |options: Options| {
        options
            .with_env_vars([("PATH", path)])
            .with_remote_binaries(fakes::remote_binaries())
    }
}

impl Scene {
    async fn new(settings: &Value) -> Self {
        let server = TestServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let fakes = Fakes::install(dir.path());
        let env = Env::with(&server, adjust(&fakes)).await;
        fs::write(env.runtime.instance().settings(), settings.to_string()).unwrap();
        Self {
            env,
            fakes,
            server,
            _dir: dir,
        }
    }

    async fn ssh(persist: &str) -> Self {
        Self::new(&json!({ "environments": {
            "vps": { "kind": "ssh", "destination": "ana@vps", "connection_persist": persist },
        } }))
        .await
    }

    fn vps() -> EnvironmentName {
        "vps".parse().unwrap()
    }

    async fn accept(&self) {
        let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
        self.env
            .runtime
            .accept_host_key(self.env.project(), &Self::vps(), &key)
            .await
            .unwrap();
    }

    fn masters(&self) -> usize {
        self.fakes
            .calls("ssh")
            .iter()
            .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
            .count()
    }

    /// O `initialize` que a sessão mandou ao `trama-remote`.
    fn initialize(&self) -> Value {
        self.fakes
            .calls("ssh")
            .iter()
            .flat_map(fakes::Call::requests)
            .find(|request| request["method"] == "initialize")
            .unwrap()["params"]
            .clone()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_initialize_takes_the_redaction_settings_and_the_environment_env_and_nothing_else() {
    let scene = Scene::new(&json!({
        "redaction": {
            "sources": { "process_env": false },
            "patterns": [{ "type": "interno", "regex": "INT-[0-9]{6}" }],
            "allow": ["env:DEBUG_TOKEN"],
        },
        "environments": { "vps": {
            "kind": "ssh", "destination": "ana@vps",
            "env": { "API_TOKEN": "${TOKEN}", "MODE": "producao" },
        } },
    }))
    .await;
    let env = &scene.env;
    env.runtime.open_workspace(env.project()).await.unwrap();
    let workspace = fs::canonicalize(env.project()).unwrap().join(".trama");
    fs::create_dir_all(&workspace).unwrap();
    fs::write(
        workspace.join("settings.json"),
        json!({ "redaction": { "patterns": [{ "type": "time", "regex": "TIME-[a-z]{8}" }] } })
            .to_string(),
    )
    .unwrap();
    let secrets = env.runtime.secrets();
    let name = |text: &str| text.parse::<SecretName>().unwrap();
    secrets
        .set(&name("TOKEN"), "valor-do-token-0123")
        .await
        .unwrap();
    secrets
        .set(&name("OUTRO"), "valor-de-outro-4567")
        .await
        .unwrap();
    scene.accept().await;
    // Num workspace, o teste também confere o checkout remoto dele.
    let checkout = scene.fakes.remote_home().join("app");
    fs::create_dir_all(&checkout).unwrap();
    env.runtime
        .set_environment_path(
            env.project(),
            &Scene::vps(),
            &checkout.display().to_string(),
        )
        .await
        .unwrap();

    let tested = env
        .runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();

    assert_eq!(tested.version, REMOTE_VERSION);
    let params = scene.initialize();
    assert_eq!(params["kind"], "ssh");
    assert_eq!(
        params["env"],
        json!({ "API_TOKEN": "valor-do-token-0123", "MODE": "producao" })
    );
    let redaction = &params["redaction"];
    assert_eq!(
        redaction["sources"],
        json!({ "checkout_files": true, "process_env": false, "credential_files": true,
                "patterns": true })
    );
    assert_eq!(
        redaction["patterns"],
        json!([{ "type": "interno", "regex": "INT-[0-9]{6}" },
               { "type": "time", "regex": "TIME-[a-z]{8}" }])
    );
    assert_eq!(redaction["allow"], json!(["env:DEBUG_TOKEN"]));
    assert_eq!(redaction["vault_names"], json!(["OUTRO", "TOKEN"]));
    let sent = params.to_string();
    assert!(!sent.contains("valor-de-outro"), "{sent}");
    assert!(!sent.contains("chave-de-teste"), "{sent}");
    let session = scene
        .fakes
        .calls("ssh")
        .into_iter()
        .find(|call| !call.requests().is_empty())
        .unwrap();
    assert!(
        session
            .args
            .iter()
            .all(|arg| !arg.contains("SendEnv") && !arg.contains("SetEnv")),
        "{:?}",
        session.args
    );
    let found = env.runtime.environments(env.project()).await.unwrap();
    assert!(found.named("vps").unwrap().last_tested_at.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_timeouts_of_the_environment_go_to_the_ssh_and_to_the_login_in_the_initialize() {
    let scene = Scene::new(&json!({ "environments": { "vps": {
        "kind": "ssh", "destination": "ana@vps",
        "login_timeout": "1m30s", "connect_timeout": "5s", "keepalive_interval": "2m",
    } } }))
    .await;
    scene.accept().await;

    scene
        .env
        .runtime
        .test_environment(scene.env.project(), &Scene::vps())
        .await
        .unwrap();

    let calls = scene.fakes.calls("ssh");
    assert!(!calls.is_empty());
    for call in &calls {
        assert_eq!(call.option("ConnectTimeout").as_deref(), Some("5"));
        assert_eq!(call.option("ServerAliveInterval").as_deref(), Some("120"));
        assert_eq!(call.option("ServerAliveCountMax").as_deref(), Some("3"));
    }
    assert_eq!(scene.initialize()["login_timeout_secs"], 90);
}

#[tokio::test(flavor = "multi_thread")]
async fn one_session_per_process_and_another_runtime_reuses_the_master_without_authenticating() {
    let scene = Scene::ssh("10m").await;
    scene.fakes.expect_private_key(PRIVATE_KEY);
    let env = &scene.env;
    env.runtime
        .store_environment_credential(
            env.project(),
            &Scene::vps(),
            EnvironmentSecret::PrivateKey {
                key: PRIVATE_KEY.to_owned(),
            },
        )
        .await
        .unwrap();
    scene.accept().await;
    env.runtime.secrets().refresh().await.unwrap();
    let redacted = env
        .runtime
        .secrets()
        .redact(&format!("a chave {PRIVATE_KEY}"));
    assert_eq!(redacted, "a chave [redacted:env:vps]");

    let first = env
        .runtime
        .environment_connection(env.project(), &Scene::vps())
        .await
        .unwrap();
    let calls = scene.fakes.calls("ssh").len();
    let again = env
        .runtime
        .environment_connection(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert!(Arc::ptr_eq(&first, &again));
    assert_eq!(scene.fakes.calls("ssh").len(), calls);

    let other = env.other_runtime(&scene.server, adjust(&scene.fakes)).await;
    other
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();

    assert_eq!(scene.masters(), 1);
    assert_eq!(scene.fakes.calls("ssh-add").len(), 1);
    let sessions = scene
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| !call.requests().is_empty())
        .count();
    assert_eq!(sessions, 2);
    assert!(
        env.runtime
            .disconnect_environment(env.project(), &Scene::vps())
            .await
            .unwrap()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn disconnect_a_new_credential_and_remove_close_the_master() {
    let scene = Scene::ssh("10m").await;
    let env = &scene.env;
    scene.accept().await;
    let vps = || env.runtime.environments(env.project());
    let connected = async |runtime: &trama_runtime::Runtime| {
        let found = runtime.environments(env.project()).await.unwrap();
        runtime
            .environment_connected(found.named("vps").unwrap())
            .await
    };

    assert_eq!(connected(&env.runtime).await, Some(false));
    env.runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert_eq!(connected(&env.runtime).await, Some(true));
    assert!(
        env.runtime
            .disconnect_environment(env.project(), &Scene::vps())
            .await
            .unwrap()
    );
    assert_eq!(connected(&env.runtime).await, Some(false));
    assert!(
        !env.runtime
            .disconnect_environment(env.project(), &Scene::vps())
            .await
            .unwrap()
    );

    env.runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();
    env.runtime
        .store_environment_credential(
            env.project(),
            &Scene::vps(),
            EnvironmentSecret::Password {
                password: "senha-nova-0123".to_owned(),
            },
        )
        .await
        .unwrap();
    assert_eq!(connected(&env.runtime).await, Some(false));

    env.runtime
        .remove_environment_credential(env.project(), &Scene::vps())
        .await
        .unwrap();
    env.runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();
    env.runtime
        .remove_environment_credential(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert_eq!(connected(&env.runtime).await, Some(false));

    env.runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert!(vps().await.unwrap().named("vps").is_some());
    env.runtime
        .remove_environment(env.project(), &Scene::vps())
        .await
        .unwrap();
    let exits = scene
        .fakes
        .calls("ssh")
        .iter()
        .filter(|call| call.has("exit"))
        .count();
    assert_eq!(exits, 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_host_key_is_compared_with_the_accepted_one_and_the_personal_known_hosts() {
    let scene = Scene::ssh("10m").await;
    let env = &scene.env;

    let first = env
        .runtime
        .scan_host_key(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert_eq!(first.accepted, Acceptance::None);
    assert!(!first.in_known_hosts);
    assert_eq!(
        first.key.fingerprint(),
        "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU"
    );
    let error = env
        .runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("trama env test vps"), "{error}");

    let known = env.home().join(".ssh");
    fs::create_dir_all(&known).unwrap();
    fs::write(
        known.join("known_hosts"),
        format!("vps.exemplo {HOST_KEY}\n"),
    )
    .unwrap();
    env.runtime
        .accept_host_key(env.project(), &Scene::vps(), &first.key)
        .await
        .unwrap();
    let same = env
        .runtime
        .scan_host_key(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert_eq!(same.accepted, Acceptance::Same);
    assert!(same.in_known_hosts);

    scene.fakes.set_host_key(OTHER_HOST_KEY);
    let changed = env
        .runtime
        .scan_host_key(env.project(), &Scene::vps())
        .await
        .unwrap();
    assert_eq!(changed.accepted, Acceptance::Different);
    let error = env
        .runtime
        .test_environment(env.project(), &Scene::vps())
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            RuntimeError::Connection(trama_environments::Error::HostKeyChanged { .. })
        ),
        "{error}"
    );
    assert!(!error.is_usage());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_container_has_no_master_and_wsl_is_refused_outside_windows() {
    let scene = Scene::new(&json!({ "environments": {
        "app": { "kind": "docker", "container": "app-1" },
        "dev": { "kind": "devcontainer", "devcontainer_path": "/obra/app" },
        "win": { "kind": "wsl" },
    } }))
    .await;
    scene.fakes.set_devcontainer_folder("/obra/app");
    let env = &scene.env;
    let found = env.runtime.environments(env.project()).await.unwrap();

    assert_eq!(
        env.runtime
            .environment_connected(found.named("app").unwrap())
            .await,
        None
    );
    let tested = env
        .runtime
        .test_environment(env.project(), &"app".parse().unwrap())
        .await
        .unwrap();
    assert!(tested.uploaded);
    let dev = env
        .runtime
        .test_environment(env.project(), &"dev".parse().unwrap())
        .await
        .unwrap();
    assert!(!dev.uploaded);
    assert_eq!(scene.fakes.calls("devcontainer").len(), 2);
    let error = env
        .runtime
        .test_environment(env.project(), &"win".parse().unwrap())
        .await
        .unwrap_err();
    assert!(
        matches!(error, RuntimeError::WslEnvironment { .. }),
        "{error}"
    );
    assert!(
        error.to_string().contains("só vale com o Trama no Windows"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_the_binary_of_the_platform_the_test_says_which_one_is_missing() {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir().unwrap();
    let fakes = Fakes::install(dir.path());
    fakes.set_uname("Linux aarch64");
    let path = fakes.path().into_string().unwrap();
    let empty = dir.path().join("binarios");
    fs::create_dir_all(&empty).unwrap();
    let env = Env::with(&server, move |options: Options| {
        options
            .with_env_vars([("PATH", path)])
            .with_remote_binaries(empty)
    })
    .await;
    fs::write(
        env.runtime.instance().settings(),
        json!({ "environments": { "app": { "kind": "docker", "container": "app-1" } } })
            .to_string(),
    )
    .unwrap();

    let error = env
        .runtime
        .test_environment(env.project(), &"app".parse().unwrap())
        .await
        .unwrap_err();

    assert!(error.to_string().contains("linux aarch64"), "{error}");
    assert!(
        error.to_string().contains("trama-remote-linux-aarch64"),
        "{error}"
    );
}
