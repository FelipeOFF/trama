//! O `trama env test`, o `trama env disconnect`, a coluna da conexão no `trama env list`, o
//! askpass e a redação da senha de um ambiente, de ponta a ponta (Seam 2, com os falsos do Seam
//! 4): a instância e a pasta home temporárias, a chave de cifra num arquivo, os `ssh`, `docker`,
//! `ssh-agent` e `ssh-add` falsos na frente do `PATH` e o `trama-remote` compilado ao lado do
//! `trama`, rodando como processo local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::Path;
use std::process::Output;

use common::anthropic::{message_end, message_start, text_block};
use common::fakes::{Fakes, HOST_KEY};
use common::pty::Pty;
use common::{
    Cli, PATIENCE, Reply, TestServer, output, output_with_stdin, stderr, stdout, tool_use_block,
};
use serde_json::json;
use tokio::process::Command;

const PASSWORD: &str = "senha-do-ambiente-0123";
const FINGERPRINT: &str = "SHA256:+DiY3wvvV6TuJJhbpZisF/zLDA0zPMSvHdkr4UvCOqU";

/// A instância com os falsos na frente do `PATH`.
struct Remote {
    cli: Cli,
    fakes: Fakes,
}

impl Remote {
    async fn new() -> Self {
        let cli = Cli::new();
        let fakes = Fakes::install(&cli.dir.path().join("falsos"));
        let remote = Self { cli, fakes };
        remote.ok(&["env", "add", "vps", "ssh", "ana@vps"]).await;
        remote
    }

    fn trama(&self) -> Command {
        let mut command = self.cli.auth();
        command.env("PATH", self.fakes.path());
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

    /// O `trama env test` com o stdin num pseudo-terminal em que a pessoa digita `keys`.
    async fn test_in_terminal(&self, keys: &[u8]) -> Output {
        let pty = Pty::open();
        let mut command = self.trama();
        command.args(["env", "test", "vps"]).stdin(pty.stdin());
        let child = command.spawn().unwrap();
        pty.type_keys(keys);
        tokio::time::timeout(PATIENCE, child.wait_with_output())
            .await
            .expect("o trama não terminou a tempo")
            .unwrap()
    }

    fn masters(&self) -> Vec<common::fakes::Call> {
        self.fakes
            .calls("ssh")
            .into_iter()
            .filter(|call| call.option("ControlMaster").as_deref() == Some("yes"))
            .collect()
    }

    /// A linha do `vps` no `trama env list`.
    async fn listed(&self) -> String {
        self.ok(&["env", "list"])
            .await
            .lines()
            .find(|line| line.starts_with("vps "))
            .unwrap()
            .to_owned()
    }
}

/// Todo o texto dos arquivos da pasta.
fn files_text(dir: &Path) -> String {
    let mut text = String::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if let Ok(content) = fs::read(&path) {
                text.push_str(&String::from_utf8_lossy(&content));
            }
        }
    }
    text
}

fn platform() -> String {
    format!("{} {}", std::env::consts::OS, std::env::consts::ARCH)
}

#[tokio::test(flavor = "multi_thread")]
async fn env_test_in_a_terminal_shows_the_fingerprint_asks_and_keeps_the_accepted_key() {
    let remote = Remote::new().await;

    let tested = remote.test_in_terminal(b"s\n").await;

    assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    let out = stdout(&tested);
    assert!(out.contains(&format!("ssh-ed25519 {FINGERPRINT}")), "{out}");
    assert!(out.contains("não está no ~/.ssh/known_hosts"), "{out}");
    assert!(stderr(&tested).contains("Aceitar esta chave para `vps`? [s/N]"));
    assert!(
        out.contains(&format!(
            "ok: o ambiente `vps` responde: trama-remote 0.1.0 em {}, enviado agora",
            platform()
        )),
        "{out}"
    );
    let state = &remote.cli.db().environment_states().unwrap()[0];
    assert_eq!(
        state.host_key.as_deref(),
        Some(format!("trama-vps {HOST_KEY}").as_str())
    );
    assert!(state.last_tested_at.is_some());
    let scans = remote
        .fakes
        .calls("ssh")
        .into_iter()
        .filter(|call| call.option("PreferredAuthentications").as_deref() == Some("none"))
        .count();
    assert_eq!(scans, 1);

    let known = remote.cli.home().join(".ssh");
    fs::create_dir_all(&known).unwrap();
    fs::write(known.join("known_hosts"), format!("vps {HOST_KEY}\n")).unwrap();
    let again = remote.run(&["env", "test", "vps"]).await;
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));
    let out = stdout(&again);
    assert!(out.contains("já está no ~/.ssh/known_hosts"), "{out}");
    assert!(out.contains("é a chave já aceita"), "{out}");
    assert!(out.contains("responde: trama-remote 0.1.0"), "{out}");
    assert!(!out.contains("enviado agora"), "{out}");
    assert_eq!(remote.masters().len(), 1);
    remote.ok(&["env", "disconnect", "vps"]).await;

    remote.fakes.set_host_key(common::fakes::OTHER_HOST_KEY);
    let changed = remote.run(&["env", "test", "vps"]).await;
    assert_eq!(changed.status.code(), Some(1));
    assert!(
        stdout(&changed).contains("atenção: a chave é diferente da que foi aceita antes"),
        "{}",
        stdout(&changed)
    );
    let unknown = remote.run(&["env", "test", "nenhum"]).await;
    assert_eq!(unknown.status.code(), Some(2), "{}", stderr(&unknown));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_terminal_or_with_a_refusal_env_test_accepts_no_key_and_exits_with_1() {
    let remote = Remote::new().await;

    let piped = remote.run(&["env", "test", "vps"]).await;
    let refused = remote.test_in_terminal(b"n\n").await;

    assert_eq!(piped.status.code(), Some(1));
    assert!(stdout(&piped).contains(FINGERPRINT), "{}", stdout(&piped));
    assert!(
        stderr(&piped).contains("a confirmação precisa de um terminal"),
        "{}",
        stderr(&piped)
    );
    assert!(stderr(&piped).contains("trama env test vps"));
    assert_eq!(refused.status.code(), Some(1));
    assert!(
        stderr(&refused).contains("não foi aceita"),
        "{}",
        stderr(&refused)
    );
    assert!(remote.cli.db().environment_states().unwrap().is_empty());
    assert!(remote.masters().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stored_password_reaches_ssh_through_the_trama_askpass_and_nowhere_else() {
    let remote = Remote::new().await;
    remote.fakes.expect_password(PASSWORD);
    let login = output_with_stdin(
        remote.trama().args(["auth", "login", "env:vps"]),
        &format!("{PASSWORD}\n"),
    )
    .await;
    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));

    let tested = remote.test_in_terminal(b"s\n").await;

    assert_eq!(tested.status.code(), Some(0), "{}", stderr(&tested));
    let masters = remote.masters();
    assert_eq!(masters.len(), 1);
    let master = &masters[0];
    assert_eq!(
        master.var("SSH_ASKPASS").as_deref(),
        Some(env!("CARGO_BIN_EXE_trama"))
    );
    assert_eq!(master.var("SSH_ASKPASS_REQUIRE").as_deref(), Some("force"));
    assert!(master.dir.join("askpass").exists());
    assert!(!stdout(&tested).contains(PASSWORD));
    assert!(!stderr(&tested).contains(PASSWORD));
    assert!(!remote.fakes.recorded_text().contains(PASSWORD));
    assert!(!files_text(&remote.cli.instance()).contains(PASSWORD));
    remote.ok(&["env", "disconnect", "vps"]).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_askpass_mode_says_why_there_is_no_password_without_showing_anything_else() {
    let remote = Remote::new().await;

    let asked = output(
        remote
            .trama()
            .env("TRAMA_ASKPASS_ENVIRONMENT", "vps")
            .arg("ana@vps's password: "),
    )
    .await;

    assert_eq!(asked.status.code(), Some(1));
    assert_eq!(stdout(&asked), "");
    assert!(
        stderr(&asked).contains("trama auth login env:vps"),
        "{}",
        stderr(&asked)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn env_disconnect_auth_login_and_remove_close_the_master_that_env_list_shows() {
    let remote = Remote::new().await;
    assert!(remote.test_in_terminal(b"s\n").await.status.success());
    assert!(
        remote.listed().await.ends_with("aberta"),
        "{}",
        remote.listed().await
    );

    let closed = remote.ok(&["env", "disconnect", "vps"]).await;
    assert!(
        closed.contains("a conexão com o ambiente `vps` foi fechada"),
        "{closed}"
    );
    assert!(remote.listed().await.ends_with("fechada"));
    let none = remote.ok(&["env", "disconnect", "vps"]).await;
    assert!(none.contains("nenhuma conexão aberta"), "{none}");

    remote.ok(&["env", "test", "vps"]).await;
    let login = output_with_stdin(
        remote.trama().args(["auth", "login", "env:vps"]),
        &format!("{PASSWORD}\n"),
    )
    .await;
    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    assert!(remote.listed().await.ends_with("fechada"));

    remote.ok(&["auth", "logout", "env:vps"]).await;
    remote.ok(&["env", "test", "vps"]).await;
    remote.ok(&["auth", "logout", "env:vps"]).await;
    assert!(remote.listed().await.ends_with("fechada"));

    remote.ok(&["env", "test", "vps"]).await;
    remote.ok(&["env", "remove", "vps"]).await;
    let exits = remote
        .fakes
        .calls("ssh")
        .iter()
        .filter(|call| call.has("exit"))
        .count();
    assert_eq!(exits, 4);
    assert_eq!(remote.masters().len(), 4);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_container_needs_no_terminal_and_a_missing_binary_is_named() {
    let remote = Remote::new().await;
    remote.ok(&["env", "add", "app", "docker", "app-1"]).await;

    let tested = remote.ok(&["env", "test", "app"]).await;
    remote.fakes.set_uname("Linux riscv64");
    let missing = remote.run(&["env", "test", "app"]).await;

    assert!(tested.contains("ok: o ambiente `app` responde"), "{tested}");
    assert!(!tested.contains("chave do host"), "{tested}");
    let line = remote
        .ok(&["env", "list"])
        .await
        .lines()
        .find(|line| line.starts_with("app "))
        .unwrap()
        .to_owned();
    assert!(line.ends_with(" -"), "{line}");
    assert_eq!(missing.status.code(), Some(1));
    let err = stderr(&missing);
    assert!(err.contains("linux riscv64"), "{err}");
    assert!(err.contains("trama-remote-linux-riscv64"), "{err}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_environment_password_is_redacted_in_the_output_and_in_the_instance_files() {
    let remote = Remote::new().await;
    let login = output_with_stdin(
        remote.trama().args(["auth", "login", "env:vps"]),
        &format!("{PASSWORD}\n"),
    )
    .await;
    assert_eq!(login.status.code(), Some(0), "{}", stderr(&login));
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_block(0, &[&format!("A senha é {PASSWORD}.")])
            + &tool_use_block(
                1,
                "toolu_1",
                "terminal",
                &json!({ "command": format!("echo {PASSWORD}") }),
            )
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10)
            + &text_block(0, &[&format!("Saiu {PASSWORD}.")])
            + &message_end("end_turn", 1),
    ));
    let mut command = remote.cli.trama(&server);
    command
        .env("TRAMA_CREDENTIALS_KEY_FILE", remote.cli.key_file())
        .args(["run", "Rode"]);

    let run = output(&mut command).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let (out, err) = (stdout(&run), stderr(&run));
    assert!(!out.contains(PASSWORD), "{out}");
    assert!(!err.contains(PASSWORD), "{err}");
    assert!(out.contains("A senha é [redacted:env:vps]."), "{out}");
    assert!(err.contains("echo [redacted:env:vps]"), "{err}");
    let kept = files_text(&remote.cli.instance());
    assert!(!kept.contains(PASSWORD));
    assert!(kept.contains("[redacted:env:vps]"));
}
