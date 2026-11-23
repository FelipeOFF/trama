//! A conferência antes do turno no `trama run` e no `trama env test`, de ponta a ponta (Seam 2,
//! com os falsos do Seam 4): a saída 1 com o ambiente e o motivo no stderr, sem turno e sem request
//! ao provider, e, quando o turno abre, a linha de divergência e os avisos no stderr.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;

use common::anthropic::{message_end, message_start, text_block};
use common::fakes::Fakes;
use common::pty::Pty;
use common::{Cli, PATIENCE, Reply, TestServer, output, stderr, stdout};
use tokio::process::Command;

fn done() -> Reply {
    Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

/// Roda o git na pasta, sem as configurações de quem roda os testes, e devolve a saída.
fn git(dir: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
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

/// Um repositório com um commit na branch e o `origin`; devolve o commit curto.
fn repository(dir: &Path, branch: &str, url: &str, text: &str) -> String {
    fs::create_dir_all(dir).unwrap();
    git(dir, &["init", "-q", "-b", branch]);
    fs::write(dir.join("a.txt"), text).unwrap();
    git(dir, &["add", "a.txt"]);
    git(dir, &["commit", "-q", "-m", "primeiro"]);
    git(dir, &["remote", "add", "origin", url]);
    git(dir, &["rev-parse", "--short=7", "HEAD"])
}

/// A instância com os falsos na frente do `PATH`, o ambiente `vps` e o servidor roteirizado.
struct Remote {
    cli: Cli,
    fakes: Fakes,
    server: TestServer,
}

impl Remote {
    async fn new() -> Self {
        let cli = Cli::new();
        let fakes = Fakes::install(&cli.dir.path().join("falsos"));
        let server = TestServer::start().await;
        let remote = Self { cli, fakes, server };
        remote.ok(&["env", "add", "vps", "ssh", "ana@vps"]).await;
        remote
    }

    fn trama(&self) -> Command {
        let mut command = self.cli.trama(&self.server);
        command
            .env("TRAMA_CREDENTIALS_KEY_FILE", self.cli.key_file())
            .env("PATH", self.fakes.path());
        command
    }

    async fn run(&self, args: &[&str]) -> Output {
        output(self.trama().args(args)).await
    }

    async fn ok(&self, args: &[&str]) -> String {
        let ran = self.run(args).await;
        assert_eq!(ran.status.code(), Some(0), "{args:?}: {}", stderr(&ran));
        stdout(&ran)
    }

    /// A chave do host aceita no `trama env test`, num pseudo-terminal.
    async fn accept(&self) {
        let pty = Pty::open();
        let mut command = self.trama();
        command.args(["env", "test", "vps"]).stdin(pty.stdin());
        let child = command.spawn().unwrap();
        pty.type_keys(b"s\n");
        let tested = tokio::time::timeout(PATIENCE, child.wait_with_output())
            .await
            .expect("o trama não terminou a tempo")
            .unwrap();
        assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    }

    /// O checkout remoto do workspace.
    fn remote(&self) -> PathBuf {
        self.fakes.remote_home().join("app")
    }

    /// O workspace aberto por um turno sem ambiente, o caminho gravado e a chave aceita.
    async fn ready(&self) {
        self.server.reply(done());
        self.ok(&["run", "Abra o workspace"]).await;
        fs::create_dir_all(self.remote()).unwrap();
        let remote = self.remote().display().to_string();
        self.ok(&["env", "path", "vps", &remote]).await;
        self.accept().await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_environment_that_does_not_answer_exits_with_1_naming_it_without_a_turn() {
    let remote = Remote::new().await;
    remote.ready().await;
    remote.fakes.unreachable();
    let requests = remote.server.requests().len();

    let ran = remote.run(&["run", "Deploya em @vps"]).await;

    assert_eq!(ran.status.code(), Some(1), "{}", stderr(&ran));
    let err = stderr(&ran);
    assert!(err.contains("`vps`"), "{err}");
    assert!(err.contains("Connection refused"), "{err}");
    assert_eq!(stdout(&ran), "");
    assert_eq!(remote.server.requests().len(), requests);
    let db = remote.cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    assert_eq!(db.list_threads(workspace, true).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_divergence_and_the_login_warning_go_to_stderr_and_env_test_shows_the_same() {
    let remote = Remote::new().await;
    let local = repository(
        &remote.cli.project(),
        "feat/x",
        "git@github.com:org/app.git",
        "local\n",
    );
    let there = repository(
        &remote.remote(),
        "main",
        "https://github.com/org/app",
        "lá\n",
    );
    remote.ready().await;
    remote.fakes.set_login_shell("/nao/existe/sh");
    let line = format!("@vps está em main@{there}; o local está em feat/x@{local}");

    remote.server.reply(done());
    let ran = remote.run(&["run", "Olhe @vps"]).await;

    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let err = stderr(&ran);
    assert!(err.contains(&line), "{err}");
    let login: Vec<&str> = err
        .lines()
        .filter(|shown| shown.contains("ambiente de login"))
        .collect();
    assert_eq!(login.len(), 1, "{err}");
    assert!(login[0].contains("`vps`"), "{err}");

    let tested = remote.run(&["env", "test", "vps"]).await;
    assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    let shown = stderr(&tested);
    assert!(shown.contains(&line), "{shown}");
    // O `trama run` marca as notas com `· `; o `trama env test` mostra a mesma linha.
    let warning = login[0].trim_start_matches("· ");
    assert!(shown.contains(warning), "{shown}");

    git(
        &remote.remote(),
        &[
            "remote",
            "set-url",
            "origin",
            "git@github.com:org/outro.git",
        ],
    );
    let refused = remote.run(&["env", "test", "vps"]).await;
    assert_eq!(refused.status.code(), Some(1), "{}", stderr(&refused));
    let err = stderr(&refused);
    assert!(err.contains("git@github.com:org/outro.git"), "{err}");
    assert!(err.contains("git@github.com:org/app.git"), "{err}");
}
