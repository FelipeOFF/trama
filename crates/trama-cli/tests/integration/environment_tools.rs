//! As tools num ambiente remoto no `trama run`, de ponta a ponta (Seam 2, com os falsos do Seam 4):
//! o aviso de que o remoto não tem sandbox, uma vez por turno, o aviso de reconexão com o nome do
//! ambiente no stderr e o ambiente de cada tool call no `trama thread show --json`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::process::Output;

use common::anthropic::{message_end, message_start, text_block};
use common::fakes::Fakes;
use common::pty::Pty;
use common::{Cli, PATIENCE, Reply, TestServer, output, stderr, stdout, tool_use_block};
use serde_json::{Value, json};
use tokio::process::Command;

fn done() -> Reply {
    Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

fn calls(calls: &[(&str, &str, Value)]) -> Reply {
    let blocks: String = calls
        .iter()
        .enumerate()
        .map(|(index, (id, tool, input))| tool_use_block(index, id, tool, input))
        .collect();
    Reply::sse(message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5))
}

/// A instância com os falsos na frente do `PATH`, o ambiente `vps` pronto e o servidor
/// roteirizado.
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
        remote.server.reply(done());
        remote.ok(&["run", "Abra o workspace"]).await;
        fs::create_dir_all(remote.remote()).unwrap();
        let path = remote.remote().display().to_string();
        remote.ok(&["env", "path", "vps", &path]).await;
        remote.accept().await;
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

    fn remote(&self) -> PathBuf {
        self.fakes.remote_home().join("app")
    }

    /// Acrescenta `extra` às settings da instância.
    fn settings(&self, extra: &Value) {
        let file = self.cli.instance().join("settings.json");
        let mut settings: Value =
            serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
        settings
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        fs::write(file, settings.to_string()).unwrap();
    }

    /// A thread mais nova do workspace.
    fn last_thread(&self) -> String {
        let db = self.cli.db();
        let workspace = db.list_workspaces().unwrap()[0].id;
        let threads = db.list_threads(workspace, true).unwrap();
        threads
            .iter()
            .max_by_key(|thread| thread.created_at)
            .unwrap()
            .id
            .to_string()
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_terminal_warns_once_that_it_has_no_sandbox_and_show_tells_where_each_call_ran() {
    let remote = Remote::new().await;
    remote.settings(&json!({ "sandbox": { "enabled": true } }));
    remote.server.reply(calls(&[
        ("toolu_remoto", "terminal", json!({ "command": "pwd" })),
        (
            "toolu_local",
            "read_file",
            json!({ "path": "nada.txt", "environment": "@localmachine" }),
        ),
    ]));
    remote.server.reply(calls(&[(
        "toolu_outro",
        "terminal",
        json!({ "command": "echo de novo" }),
    )]));
    remote.server.reply(done());

    let ran = remote.run(&["run", "Rode em @vps"]).await;

    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let err = stderr(&ran);
    let warned: Vec<&str> = err
        .lines()
        .filter(|line| line.contains("sandbox"))
        .collect();
    assert_eq!(warned.len(), 1, "{err}");
    assert!(warned[0].contains("`vps`"), "{err}");

    let shown: Value = serde_json::from_str(
        &remote
            .ok(&["thread", "show", "--json", &remote.last_thread()])
            .await,
    )
    .unwrap();
    let mut placed = Vec::new();
    for turn in shown["turns"].as_array().unwrap() {
        for message in turn["messages"].as_array().unwrap() {
            for block in message["content"].as_array().unwrap() {
                if block["type"] == "tool_use" {
                    placed.push((
                        block["id"].as_str().unwrap().to_owned(),
                        block["environment"].clone(),
                    ));
                }
            }
        }
    }
    assert_eq!(
        placed,
        [
            ("toolu_remoto".to_owned(), json!("vps")),
            ("toolu_local".to_owned(), json!("localmachine")),
            ("toolu_outro".to_owned(), json!("vps")),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reconnection_in_the_middle_of_the_turn_warns_on_stderr_with_the_environment_name() {
    let remote = Remote::new().await;
    let once = remote.cli.dir.path().join("derrubou");
    let hook = json!({ "type": "command", "command": format!(
        "[ -f '{once}' ] || {{ : > '{once}'; : > '{fall}'; }}",
        once = once.display(),
        fall = remote.fakes.bin().join("drop-session").display(),
    ) });
    remote.settings(&json!({ "hooks": { "PreToolUse": [{ "matcher": "*", "hooks": [hook] }] } }));
    fs::write(remote.remote().join("a.txt"), "remoto\n").unwrap();
    remote.server.reply(calls(&[(
        "toolu_1",
        "read_file",
        json!({ "path": "a.txt" }),
    )]));
    remote.server.reply(calls(&[(
        "toolu_2",
        "read_file",
        json!({ "path": "a.txt" }),
    )]));
    remote.server.reply(done());

    let ran = remote.run(&["run", "Leia em @vps"]).await;

    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let err = stderr(&ran);
    assert!(
        err.lines()
            .any(|line| line.contains("reconectou") && line.contains("`vps`")),
        "{err}"
    );
}
