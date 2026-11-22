//! A elicitation dos servidores MCP no terminal (I37): com o stdin num TTY, o `trama run` pergunta
//! à pessoa, campo a campo num formulário ou mostrando o link de uma página, e manda a resposta
//! ao servidor; sem TTY, a pergunta vai ao servidor como `decline`. O stdin do processo é um
//! pseudo-terminal, e o servidor é o falso do `trama-mcp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};

use common::anthropic::{message_end, message_start, text_block};
use common::pty::Pty;
use common::{Cli, PATIENCE, Reply, TestServer, output, read_until, stderr, tool_use_block};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr};

/// O servidor MCP falso do `trama-mcp`, que o `cargo test --workspace` compila ao lado do
/// `trama`.
fn fake_server() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_trama")).with_file_name("trama-mcp-fake-server");
    assert!(
        path.is_file(),
        "o servidor MCP falso não está em {}: rode os testes com --workspace",
        path.display()
    );
    path
}

/// Um turno em que o modelo chama a tool `pergunta` do servidor `fake`, que pergunta à pessoa
/// com estes parâmetros do `elicitation/create`.
struct Scene {
    server: TestServer,
    cli: Cli,
    script: tempfile::TempDir,
}

impl Scene {
    async fn new(elicit: &Value) -> Self {
        let server = TestServer::start().await;
        server.reply(Reply::sse(
            message_start("msg_1", 10)
                + &tool_use_block(
                    0,
                    "toolu_1",
                    "invoke_mcp_tool",
                    &json!({"tool_id": "fake__pergunta", "arguments": {}}),
                )
                + &message_end("tool_use", 5),
        ));
        server.reply(Reply::sse(
            message_start("msg_2", 10) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
        ));
        let cli = Cli::new();
        let script = tempfile::tempdir().unwrap();
        fs::write(
            script.path().join("server.json"),
            json!({"tools": [{"name": "pergunta", "reply": {"elicit": elicit}}]}).to_string(),
        )
        .unwrap();
        fs::create_dir_all(cli.instance()).unwrap();
        fs::write(
            cli.instance().join("settings.json"),
            json!({"mcp": {"servers": {"fake": {
                "command": fake_server(),
                "args": [script.path()],
                "env": {"LLVM_PROFILE_FILE": script.path().join("profile-%p.profraw")},
            }}}})
            .to_string(),
        )
        .unwrap();
        Self {
            server,
            cli,
            script,
        }
    }

    /// O `trama run` com o stdin no pseudo-terminal.
    fn start(&self, pty: &Pty) -> (Child, ChildStderr) {
        let mut child = self
            .cli
            .trama(&self.server)
            .args(["run", "Pergunte"])
            .stdin(pty.stdin())
            .spawn()
            .unwrap();
        let err = child.stderr.take().unwrap();
        (child, err)
    }

    /// As respostas que o servidor recebeu.
    fn answers(&self) -> Vec<Value> {
        fs::read_to_string(self.script.path().join("elicitations.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|line| serde_json::from_str::<Value>(line).unwrap()["answer"].clone())
            .collect()
    }
}

/// Espera o processo terminar e devolve o código e o stderr inteiro.
async fn finish(child: Child, mut err: ChildStderr, mut shown: String) -> (Option<i32>, String) {
    tokio::time::timeout(PATIENCE, async {
        let mut rest = Vec::new();
        err.read_to_end(&mut rest).await.unwrap();
        shown.push_str(&String::from_utf8_lossy(&rest));
        let output = child.wait_with_output().await.unwrap();
        (output.status.code(), shown)
    })
    .await
    .expect("o trama não terminou a tempo")
}

/// As linhas do stderr, sem o aviso do workspace novo e as das tools.
fn lines(shown: &str) -> Vec<&str> {
    shown
        .lines()
        .filter(|line| !line.contains("workspace novo") && !line.contains("invoke_mcp_tool"))
        .collect()
}

fn form() -> Value {
    // Em ordem alfabética: o servidor falso manda os campos nessa ordem com ou sem o
    // `preserve_order` do serde_json, que depende de com quais crates ele foi compilado.
    json!({
        "mode": "form",
        "message": "Quem é você?",
        "requestedSchema": {
            "type": "object",
            "properties": {
                "idade": {"type": "integer", "title": "Idade"},
                "nome": {"type": "string", "title": "Nome"},
            },
            "required": ["nome"],
        },
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_terminal_the_form_asks_field_by_field_and_the_answer_goes_to_the_server() {
    let scene = Scene::new(&form()).await;
    let pty = Pty::open();
    let (child, mut err) = scene.start(&pty);

    let mut shown = read_until(&mut err, "  Idade (número inteiro, opcional): ").await;
    pty.type_keys(b"x\r");
    shown.push_str(&read_until(&mut err, "  Idade (número inteiro, opcional): ").await);
    pty.type_keys(b"30\r");
    shown.push_str(&read_until(&mut err, "  Nome: ").await);
    pty.type_keys(b"Ana\r");
    let (code, shown) = finish(child, err, shown).await;

    assert_eq!(code, Some(0), "{shown}");
    assert_eq!(
        scene.answers(),
        [json!({"action": "accept", "content": {"idade": 30, "nome": "Ana"}})]
    );
    assert!(
        lines(&shown).contains(&"· o servidor MCP `fake` pergunta: Quem é você?"),
        "{shown}"
    );
    assert!(pty.is_restored(), "o terminal não voltou ao modo de antes");
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_terminal_escape_cancels_the_form() {
    let scene = Scene::new(&form()).await;
    let pty = Pty::open();
    let (child, mut err) = scene.start(&pty);

    let shown = read_until(&mut err, "  Idade (número inteiro, opcional): ").await;
    pty.type_keys(b"\x1b");
    let (code, shown) = finish(child, err, shown).await;

    assert_eq!(code, Some(0), "{shown}");
    assert_eq!(scene.answers(), [json!({"action": "cancel"})]);
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_terminal_a_page_shows_the_link_and_waits_for_the_enter() {
    let scene = Scene::new(&json!({
        "mode": "url",
        "message": "Entre na conta",
        "url": "https://example.com/entrar",
        "elicitationId": "login-1",
    }))
    .await;
    let pty = Pty::open();
    let (child, mut err) = scene.start(&pty);

    let shown = read_until(&mut err, "Enter confirma, n recusa, Esc cancela: ").await;
    pty.type_keys(b"\r");
    let (code, shown) = finish(child, err, shown).await;

    assert_eq!(code, Some(0), "{shown}");
    assert_eq!(scene.answers(), [json!({"action": "accept"})]);
    let lines = lines(&shown);
    let at = lines
        .iter()
        .position(|line| {
            *line == "· o servidor MCP `fake` pede que você abra uma página: Entre na conta"
        })
        .unwrap_or_else(|| panic!("{shown}"));
    assert_eq!(lines[at + 1], "  https://example.com/entrar");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_terminal_the_question_goes_to_the_server_as_a_decline() {
    let scene = Scene::new(&form()).await;

    let run = output(scene.cli.trama(&scene.server).args(["run", "Pergunte"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(scene.answers(), [json!({"action": "decline"})]);
    assert!(
        stderr(&run).contains(
            "o servidor MCP `fake` perguntou: Quem é você?; sem terminal para responder, a \
             pergunta foi recusada"
        ),
        "{}",
        stderr(&run)
    );
}
