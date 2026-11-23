//! A conferência antes do turno (R07, R20, J06, J27): cada ambiente citado no prompt responde,
//! mostra a chave do host aceita, numa conexão sem autenticação fora da mestra, tem o
//! `trama-remote` certo e o checkout remoto do workspace, com o remote e o HEAD de cada
//! repositório, antes de o turno abrir. Os `ssh` e `docker` falsos estão no `PATH` do runtime, o
//! `trama-remote` roda como processo local, e os repositórios são repositórios git temporários com
//! remotes fictícios.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use common::anthropic::{message_end, message_start, text_block};
use common::fakes::{self, Fakes, HOST_KEY, OTHER_HOST_KEY};
use common::{Env, Reply, TestServer, finish};
use serde_json::{Value, json};
use tempfile::TempDir;
use trama_core::CheckoutId;
use trama_runtime::environments::{EnvironmentName, HostKey};
use trama_runtime::{Options, Prompt, RuntimeError, TurnEvent};

fn done() -> Reply {
    Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Roda o git na pasta, sem as configurações de quem roda os testes, e devolve a saída.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "Teste")
        .env("GIT_AUTHOR_EMAIL", "teste@example.com")
        .env("GIT_COMMITTER_NAME", "Teste")
        .env("GIT_COMMITTER_EMAIL", "teste@example.com")
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Um repositório na pasta, com um commit do arquivo `texto` na branch e o `origin` em `url`;
/// devolve o commit.
fn repository(dir: &Path, branch: &str, url: &str, text: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", branch]);
    fs::write(dir.join("a.txt"), text).unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "-q", "-m", "primeiro"]);
    git(dir, &["remote", "add", "origin", url]);
    git(dir, &["rev-parse", "HEAD"])
}

/// As refs e o HEAD do repositório, para conferir que nada mudou.
fn refs(dir: &Path) -> String {
    format!(
        "{}\n{}",
        git(dir, &["for-each-ref"]),
        fs::read_to_string(dir.join(".git").join("HEAD")).unwrap()
    )
}

fn vps() -> EnvironmentName {
    "vps".parse().unwrap()
}

/// Um runtime com os falsos no `PATH`, o `trama-remote` compilado como binário do ambiente e o
/// ambiente `vps` nas settings.
struct Scene {
    env: Env,
    fakes: Fakes,
    server: TestServer,
    _dir: TempDir,
}

impl Scene {
    async fn new() -> Self {
        Self::with(
            &json!({ "kind": "ssh", "destination": "ana@vps" }),
            |options| options.with_remote_binaries(fakes::remote_binaries()),
        )
        .await
    }

    async fn with(vps: &Value, binaries: impl FnOnce(Options) -> Options) -> Self {
        Self::with_vars(vps, binaries, &[]).await
    }

    async fn with_vars(
        vps: &Value,
        binaries: impl FnOnce(Options) -> Options,
        extra: &[(&str, &str)],
    ) -> Self {
        let server = TestServer::start().await;
        let dir = tempfile::tempdir().unwrap();
        let fakes = Fakes::install(dir.path());
        let path = fakes.path().into_string().unwrap();
        let extra: Vec<(String, String)> = extra
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        let env = Env::with(&server, move |options| {
            let vars = extra
                .iter()
                .map(|(name, value)| (name.clone(), value.clone()))
                .chain([("PATH".to_owned(), path.clone())]);
            binaries(options.with_env_vars(vars))
        })
        .await;
        fs::write(
            env.runtime.instance().settings(),
            json!({ "environments": { "vps": vps } }).to_string(),
        )
        .unwrap();
        Self {
            env,
            fakes,
            server,
            _dir: dir,
        }
    }

    /// O checkout remoto do workspace, no home do lado de lá.
    fn remote(&self) -> PathBuf {
        self.fakes.remote_home().join("app")
    }

    async fn checkout(&self) -> CheckoutId {
        let opened = self
            .env
            .runtime
            .open_workspace(self.env.project())
            .await
            .unwrap();
        opened.opened.checkout.id
    }

    async fn accept(&self) {
        let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
        self.env
            .runtime
            .accept_host_key(self.env.project(), &vps(), &key)
            .await
            .unwrap();
    }

    async fn set_path(&self, path: &Path) {
        self.env
            .runtime
            .set_environment_path(self.env.project(), &vps(), &path.display().to_string())
            .await
            .unwrap();
    }

    /// O workspace aberto, a chave aceita e o caminho do checkout remoto gravado.
    async fn ready(&self) -> CheckoutId {
        let checkout = self.checkout().await;
        self.accept().await;
        self.set_path(&self.remote()).await;
        checkout
    }

    /// Começa um turno numa thread nova com o prompt e espera o fim; devolve os eventos.
    async fn turn(
        &self,
        checkout: CheckoutId,
        prompt: &str,
    ) -> Result<Vec<TurnEvent>, RuntimeError> {
        self.server.reply(done());
        let handle = self
            .env
            .runtime
            .start_thread(checkout, Prompt::text(prompt))
            .await?;
        let (events, outcome) = finish(handle).await;
        assert!(
            matches!(outcome.turn.state, trama_core::TurnState::Completed { .. }),
            "{:?}",
            outcome.turn.state
        );
        Ok(events)
    }

    /// O turno que a conferência barra: o erro, sem thread no banco e sem request ao provider.
    async fn refused(&self, checkout: CheckoutId, prompt: &str) -> String {
        let before = self.server.requests().len();
        let error = self
            .env
            .runtime
            .start_thread(checkout, Prompt::text(prompt))
            .await
            .map(|_| ())
            .unwrap_err();
        assert!(!error.is_usage(), "{error}");
        assert_eq!(self.server.requests().len(), before, "{error}");
        error.to_string()
    }

    fn threads(&self, checkout: CheckoutId) -> usize {
        let db = self.env.other_connection();
        let workspace = db.checkout(checkout).unwrap().workspace_id;
        db.list_threads(workspace, true).unwrap().len()
    }

    /// As conexões sem autenticação, as que leem a chave do host.
    fn scans(&self) -> usize {
        self.fakes
            .calls("ssh")
            .iter()
            .filter(|call| call.option("PreferredAuthentications").as_deref() == Some("none"))
            .count()
    }
}

/// Os avisos de ambiente do turno.
fn notices(events: &[TurnEvent]) -> Vec<String> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::EnvironmentNotice { notice } => Some(notice.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_without_an_environment_opens_no_connection_and_one_citing_it_checks_it_first() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote()).unwrap();
    let checkout = scene.ready().await;

    scene.turn(checkout, "Olá, sem ambiente").await.unwrap();
    assert!(scene.fakes.calls("ssh").is_empty());

    let events = scene.turn(checkout, "Olhe @vps").await.unwrap();

    assert_eq!(scene.scans(), 1);
    assert_eq!(scene.fakes.received("initialize"), 1);
    assert_eq!(scene.fakes.received("git/status"), 1);
    assert!(notices(&events).is_empty(), "{events:?}");
    assert_eq!(scene.threads(checkout), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_that_does_not_answer_fails_before_the_turn_with_its_name_and_reason() {
    let scene = Scene::new().await;
    let checkout = scene.ready().await;
    scene.fakes.unreachable();

    let error = scene.refused(checkout, "Deploya em @vps").await;

    assert!(error.contains("`vps`"), "{error}");
    assert!(error.contains("Connection refused"), "{error}");
    assert_eq!(scene.threads(checkout), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stopped_container_fails_before_the_turn_with_what_the_cli_said() {
    let scene = Scene::with(
        &json!({ "kind": "docker", "container": "app-1" }),
        |options| options.with_remote_binaries(fakes::remote_binaries()),
    )
    .await;
    let checkout = scene.checkout().await;
    scene.set_path(&scene.remote()).await;
    scene.fakes.set_container("outro");

    let error = scene.refused(checkout, "Rode em @vps").await;

    assert!(error.contains("`vps`"), "{error}");
    assert!(error.contains("No such container: app-1"), "{error}");
    assert_eq!(scene.threads(checkout), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_without_an_accepted_key_sends_to_env_test_and_run_never_accepts_one() {
    let scene = Scene::new().await;
    let checkout = scene.checkout().await;
    scene.set_path(&scene.remote()).await;

    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(error.contains("`vps`"), "{error}");
    assert!(error.contains("trama env test vps"), "{error}");
    let states = scene.env.other_connection().environment_states().unwrap();
    assert!(
        states.iter().all(|state| state.host_key.is_none()),
        "{states:?}"
    );
    assert_eq!(scene.threads(checkout), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_host_key_that_changes_between_two_turns_fails_the_second_even_with_the_master_alive() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote()).unwrap();
    let checkout = scene.ready().await;
    scene.turn(checkout, "Olhe @vps").await.unwrap();
    assert!(
        scene
            .env
            .runtime
            .environment_connected(
                scene
                    .env
                    .runtime
                    .environments(scene.env.project())
                    .await
                    .unwrap()
                    .named("vps")
                    .unwrap()
            )
            .await
            .unwrap()
    );

    scene.fakes.set_host_key(OTHER_HOST_KEY);
    let error = scene.refused(checkout, "Olhe @vps de novo").await;

    assert!(error.contains("não é a aceita"), "{error}");
    assert!(error.contains("trama env test vps"), "{error}");
    assert_eq!(scene.scans(), 2, "uma conexão sem autenticação por turno");
    assert_eq!(scene.threads(checkout), 1);
    let state = &scene.env.other_connection().environment_states().unwrap()[0];
    assert_eq!(
        state.host_key.as_deref(),
        Some(format!("trama-vps {HOST_KEY}").as_str())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_binary_for_the_environment_the_run_says_which_one_is_missing() {
    let empty = tempfile::tempdir().unwrap();
    let binaries = empty.path().to_path_buf();
    let scene = Scene::with(
        &json!({ "kind": "ssh", "destination": "ana@vps" }),
        move |options| options.with_remote_binaries(binaries),
    )
    .await;
    let checkout = scene.ready().await;

    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(error.contains("falta o binário do trama-remote"), "{error}");
    assert!(
        error.contains(&format!(
            "trama-remote-{}-{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        )),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_without_a_path_sends_to_env_path_and_a_missing_path_is_named() {
    let scene = Scene::new().await;
    let checkout = scene.checkout().await;
    scene.accept().await;

    let unset = scene.refused(checkout, "Olhe @vps").await;
    assert!(unset.contains("`vps`"), "{unset}");
    assert!(unset.contains("trama env path vps <caminho>"), "{unset}");

    // Sem caminho, a conferência falha, mas a conexão fica aberta para o próximo turno.
    let again = scene.refused(checkout, "Olhe @vps de novo").await;
    assert!(again.contains("trama env path vps <caminho>"), "{again}");
    assert_eq!(
        scene.fakes.received("initialize"),
        1,
        "a conexão aberta sem caminho fica na sessão para o próximo turno"
    );

    scene.set_path(&scene.remote()).await;
    let missing = scene.refused(checkout, "Olhe @vps").await;
    assert!(
        missing.contains(&scene.remote().display().to_string()),
        "{missing}"
    );
    assert!(missing.contains("não existe"), "{missing}");
    assert_eq!(scene.threads(checkout), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_path_changed_in_the_settings_counts_in_the_next_check_without_restarting() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote()).unwrap();
    let checkout = scene.ready().await;
    scene.turn(checkout, "Olhe @vps").await.unwrap();

    let elsewhere = scene.fakes.remote_home().join("outro");
    scene.set_path(&elsewhere).await;
    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(error.contains(&elsewhere.display().to_string()), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_git_variable_of_the_process_does_not_divert_the_local_repository_read() {
    let scene = Scene::with_vars(
        &json!({ "kind": "ssh", "destination": "ana@vps" }),
        |options| options.with_remote_binaries(fakes::remote_binaries()),
        &[("GIT_DIR", "/definitivamente/outro")],
    )
    .await;
    repository(
        &scene.env.project(),
        "main",
        "git@github.com:org/app.git",
        "igual\n",
    );
    git(
        scene.fakes.remote_home().as_path(),
        &[
            "clone",
            "-q",
            &scene.env.project().display().to_string(),
            "app",
        ],
    );
    git(
        &scene.remote(),
        &["remote", "set-url", "origin", "https://github.com/org/app"],
    );
    let checkout = scene.ready().await;

    let events = scene.turn(checkout, "Olhe @vps").await.unwrap();

    assert!(notices(&events).is_empty(), "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn equivalent_remote_urls_pass_and_branch_and_commit_differences_become_a_line_without_fetch()
{
    let scene = Scene::new().await;
    let local = repository(
        &scene.env.project(),
        "feat/x",
        "git@github.com:org/app.git",
        "local\n",
    );
    let remote = repository(
        &scene.remote(),
        "main",
        "https://github.com/org/app",
        "remoto\n",
    );
    let checkout = scene.ready().await;
    let before = refs(&scene.remote());

    let events = scene.turn(checkout, "Deploya em @vps").await.unwrap();

    assert_eq!(
        notices(&events),
        [format!(
            "@vps está em main@{}; o local está em feat/x@{}",
            &remote[..7],
            &local[..7]
        )]
    );
    assert_eq!(refs(&scene.remote()), before);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_same_branch_and_commit_give_no_line_and_ssh_urls_count_as_the_same() {
    let scene = Scene::new().await;
    repository(
        &scene.env.project(),
        "main",
        "ssh://git@github.com/org/app",
        "igual\n",
    );
    git(
        scene.fakes.remote_home().as_path(),
        &[
            "clone",
            "-q",
            &scene.env.project().display().to_string(),
            "app",
        ],
    );
    git(
        &scene.remote(),
        &["remote", "set-url", "origin", "git@github.com:org/app.git"],
    );
    let checkout = scene.ready().await;

    let events = scene.turn(checkout, "Olhe @vps").await.unwrap();

    assert!(notices(&events).is_empty(), "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_different_remote_fails_showing_both_urls() {
    let scene = Scene::new().await;
    repository(
        &scene.env.project(),
        "main",
        "git@github.com:org/app.git",
        "a\n",
    );
    repository(
        &scene.remote(),
        "main",
        "git@github.com:org/outro.git",
        "a\n",
    );
    let checkout = scene.ready().await;

    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(error.contains("`vps`"), "{error}");
    assert!(error.contains("git@github.com:org/app.git"), "{error}");
    assert!(error.contains("git@github.com:org/outro.git"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_head_that_resolves_to_no_commit_fails_naming_the_repository() {
    let scene = Scene::new().await;
    repository(
        &scene.env.project(),
        "main",
        "git@github.com:org/app.git",
        "a\n",
    );
    fs::create_dir_all(scene.remote()).unwrap();
    git(&scene.remote(), &["init", "-q", "-b", "main"]);
    git(
        &scene.remote(),
        &["remote", "add", "origin", "git@github.com:org/app.git"],
    );
    let checkout = scene.ready().await;

    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(error.contains("`vps`"), "{error}");
    assert!(error.contains("HEAD"), "{error}");
    assert!(error.contains("não resolve para um commit"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn each_repository_is_checked_at_the_same_relative_path_and_a_missing_one_is_a_warning() {
    let scene = Scene::new().await;
    let project = scene.env.project();
    let local = repository(
        &project.join("api"),
        "main",
        "git@github.com:org/api.git",
        "a\n",
    );
    repository(
        &project.join("web"),
        "main",
        "git@github.com:org/web.git",
        "w\n",
    );
    let remote = repository(
        &scene.remote().join("api"),
        "deploy",
        "https://github.com/org/api.git",
        "b\n",
    );
    let checkout = scene.ready().await;

    let events = scene.turn(checkout, "Olhe @vps").await.unwrap();

    let notices = notices(&events);
    assert_eq!(notices.len(), 2, "{notices:?}");
    assert_eq!(
        notices[0],
        format!(
            "@vps está em deploy@{}; o local está em main@{} (repositório `api`)",
            &remote[..7],
            &local[..7]
        )
    );
    assert!(notices[1].contains("`web`"), "{notices:?}");
    assert!(notices[1].contains("não está"), "{notices:?}");
    assert!(
        notices[1].contains(&scene.remote().join("web").display().to_string()),
        "{notices:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_checkout_without_the_git_of_the_root_repository_fails_with_the_local_remote() {
    let scene = Scene::new().await;
    repository(
        &scene.env.project(),
        "main",
        "https://ana:segredo-do-remote-123@github.com/org/app.git",
        "l\n",
    );
    // O caminho aponta a pasta pai do checkout, que não tem git.
    fs::create_dir_all(scene.remote()).unwrap();
    let checkout = scene.ready().await;

    let error = scene.refused(checkout, "Olhe @vps").await;

    assert!(
        error.contains("repositório da raiz do workspace"),
        "{error}"
    );
    assert!(error.contains("não tem git"), "{error}");
    assert!(
        error.contains("https://[redacted]@github.com/org/app.git"),
        "{error}"
    );
    assert!(!error.contains("segredo-do-remote"), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_workspace_without_git_only_checks_that_the_remote_path_exists() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote()).unwrap();
    // Um repositório do lado de lá não conta: o workspace local não tem git.
    repository(
        &scene.remote().join("api"),
        "main",
        "git@github.com:org/api.git",
        "a\n",
    );
    let checkout = scene.ready().await;

    let events = scene.turn(checkout, "Olhe @vps").await.unwrap();

    assert!(notices(&events).is_empty(), "{events:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_login_environment_that_falls_back_to_the_session_warns_once_naming_the_environment() {
    let scene = Scene::new().await;
    fs::create_dir_all(scene.remote()).unwrap();
    scene.fakes.set_login_shell("/nao/existe/sh");
    let checkout = scene.ready().await;

    let events = scene.turn(checkout, "Olhe @vps e @vps").await.unwrap();

    let notices = notices(&events);
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(notices[0].contains("`vps`"), "{notices:?}");
    assert!(notices[0].contains("ambiente de login"), "{notices:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn env_test_runs_the_same_checkout_check_for_the_current_workspace() {
    let scene = Scene::new().await;
    let local = repository(
        &scene.env.project(),
        "feat/x",
        "git@github.com:org/app.git",
        "l\n",
    );
    let remote = repository(&scene.remote(), "main", "git@github.com:org/app.git", "r\n");
    scene.ready().await;

    let tested = scene
        .env
        .runtime
        .test_environment(scene.env.project(), &vps())
        .await
        .unwrap();

    assert_eq!(
        tested.warnings,
        [format!(
            "@vps está em main@{}; o local está em feat/x@{}",
            &remote[..7],
            &local[..7]
        )]
    );

    git(
        &scene.remote(),
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:org/outro.git",
        ],
    );
    let error = scene
        .env
        .runtime
        .test_environment(scene.env.project(), &vps())
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("git@github.com:org/outro.git"),
        "{error}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_virtual_workspace_maps_its_members_as_subfolders_of_the_remote_root() {
    let scene = Scene::new().await;
    let base = fs::canonicalize(scene.env.dir.path()).unwrap();
    let local = repository(
        &base.join("work/api"),
        "main",
        "git@github.com:org/api.git",
        "a\n",
    );
    fs::create_dir_all(base.join("notes")).unwrap();
    let remote = repository(
        &scene.remote().join("api"),
        "deploy",
        "https://github.com/org/api.git",
        "b\n",
    );
    let created = scene
        .env
        .runtime
        .create_virtual_workspace(
            "espalhado",
            &[
                ("api".to_owned(), base.join("work/api")),
                ("notes".to_owned(), base.join("notes")),
            ],
        )
        .await
        .unwrap();
    let root = created.opened.checkout.root.clone();
    let key = HostKey::from_line(&format!("x {HOST_KEY}")).unwrap();
    scene
        .env
        .runtime
        .accept_host_key(&root, &vps(), &key)
        .await
        .unwrap();
    scene
        .env
        .runtime
        .set_environment_path(&root, &vps(), &scene.remote().display().to_string())
        .await
        .unwrap();
    scene.server.reply(done());

    let handle = scene
        .env
        .runtime
        .start_thread(created.opened.checkout.id, Prompt::text("Olhe @vps"))
        .await
        .unwrap();
    let (events, _) = finish(handle).await;

    let notices = notices(&events);
    assert_eq!(
        notices,
        [format!(
            "@vps está em deploy@{}; o local está em main@{} (repositório `api`)",
            &remote[..7],
            &local[..7]
        )]
    );
}
