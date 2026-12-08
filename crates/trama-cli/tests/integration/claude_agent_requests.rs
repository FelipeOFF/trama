//! Os pedidos do Claude Agent no terminal (H23): num TTY, o `trama run` pergunta à pessoa e manda
//! a escolha ao agente; Esc ou Ctrl-D responde `cancelled`. O stdin do processo é um
//! pseudo-terminal, e o agente é o falso do `trama-acp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::process::Output;

use common::agent::{ClaudeAgent, chunk, idle, turn_start};
use common::pty::Pty;
use common::{Cli, PATIENCE};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::process::{Child, ChildStderr};

fn script(steps: impl IntoIterator<Item = Value>) -> Value {
    let mut launch = turn_start();
    launch.extend(steps);
    json!([launch])
}

fn ask_permission() -> Value {
    json!({"request": {"id": 7, "method": "session/request_permission", "params": {
        "sessionId": "sess-1",
        "title": "Rodar cargo test?",
        "subject": {"type": "command", "command": "cargo test", "cwd": "/repo"},
        "options": [
            {"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"},
            {"optionId": "reject", "name": "Rejeitar", "kind": "reject_once"},
        ],
    }}})
}

/// A resposta que o agente recebeu ao pedido `id`.
fn answer(agent: &ClaudeAgent, id: &Value) -> Value {
    agent
        .received()
        .into_iter()
        .find(|message| message.get("method").is_none() && message["id"] == *id)
        .map(|message| message["result"].clone())
        .expect("o agente não recebeu resposta ao pedido")
}

/// O `trama run` no Claude Agent com o stdin no pseudo-terminal.
fn start(cli: &Cli, agent: &ClaudeAgent, pty: &Pty, args: &[&str]) -> (Child, ChildStderr) {
    cli.claude_agent_on();
    let mut child = cli
        .bare()
        .env("TRAMA_HOME", cli.instance())
        .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
        .args(["run", "--model", "claude-agent/default"])
        .args(args)
        .stdin(pty.stdin())
        .spawn()
        .unwrap();
    let err = child.stderr.take().unwrap();
    (child, err)
}

/// Lê o stderr até ele mostrar `text`, e devolve o que chegou.
async fn until(err: &mut ChildStderr, shown: &mut String, text: &str) {
    tokio::time::timeout(PATIENCE, async {
        while !shown.contains(text) {
            let mut piece = [0; 256];
            let read = err.read(&mut piece).await.unwrap();
            assert_ne!(
                read, 0,
                "o stderr fechou antes de mostrar {text:?}: {shown}"
            );
            shown.push_str(&String::from_utf8_lossy(&piece[..read]));
        }
    })
    .await
    .unwrap_or_else(|_| panic!("o stderr não mostrou {text:?}: {shown}"));
}

/// Espera o processo terminar e devolve a saída, com o stderr inteiro.
async fn finish(child: Child, mut err: ChildStderr, mut shown: String) -> (Output, String) {
    let output = tokio::time::timeout(PATIENCE, async {
        let mut rest = Vec::new();
        err.read_to_end(&mut rest).await.unwrap();
        shown.push_str(&String::from_utf8_lossy(&rest));
        child.wait_with_output().await.unwrap()
    })
    .await
    .expect("o trama não terminou a tempo");
    (output, shown)
}

/// As linhas do stderr, sem o aviso do workspace novo.
fn lines(shown: &str) -> Vec<&str> {
    shown
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn in_a_terminal_the_permission_shows_the_options_and_sends_the_choice() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"response": 7}),
        chunk("msg-1", "Não rodei."),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();

    until(&mut err, &mut shown, "Esc cancela): ").await;
    // Uma seta não escolhe nada; o número errado pede outro.
    pty.type_keys(b"\x1b[A");
    pty.type_keys(b"9\r");
    until(&mut err, &mut shown, "de 1 a 2").await;
    pty.type_keys(b"2\r");
    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "Não rodei.\n");
    assert_eq!(
        lines(&shown),
        [
            "· o agente pede permissão: Rodar cargo test?",
            "  $ cargo test  (em /repo)",
            "  1. Permitir",
            "  2. Rejeitar",
            "  escolha (1-2, Esc cancela): 9",
            "  escolha um número de 1 a 2",
            "  escolha (1-2, Esc cancela): 2",
        ]
    );
    assert_eq!(
        answer(&agent, &json!(7)),
        json!({"outcome": {"outcome": "selected", "optionId": "reject"}})
    );
    assert!(pty.is_restored(), "o terminal não voltou ao modo de antes");
}

#[tokio::test(flavor = "multi_thread")]
async fn escape_and_ctrl_d_answer_the_requests_cancelled() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"response": 7}),
        json!({"request": {"id": "el-1", "method": "elicitation/create", "params": {
            "sessionId": "sess-1",
            "mode": "form",
            "message": "Preciso do seu nome",
            "requestedSchema": {"type": "object", "properties": {"name": {"type": "string"}}},
        }}}),
        json!({"response": "el-1"}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();

    until(&mut err, &mut shown, "Esc cancela): ").await;
    pty.type_keys(b"\x1b");
    until(&mut err, &mut shown, "name (opcional): ").await;
    pty.type_keys(b"\x04");
    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    let shown = lines(&shown);
    assert_eq!(
        shown[4..7],
        [
            "  escolha (1-2, Esc cancela): ",
            "  pedido cancelado",
            "· o agente pergunta: Preciso do seu nome"
        ]
    );
    assert_eq!(shown[7..], ["  name (opcional): ", "  pedido cancelado"]);
    assert_eq!(
        answer(&agent, &json!(7)),
        json!({"outcome": {"outcome": "cancelled"}})
    );
    assert_eq!(answer(&agent, &json!("el-1")), json!({"action": "cancel"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_form_is_asked_field_by_field_and_sent_with_the_typed_values() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        json!({"request": {"id": "el-1", "method": "elicitation/create", "params": {
            "sessionId": "sess-1",
            "mode": "form",
            "message": "Dados do cadastro",
            "requestedSchema": {
                "type": "object",
                "properties": {
                    "age": {"type": "integer", "title": "Idade", "minimum": 0},
                    "color": {"type": "string", "title": "Cor", "oneOf": [
                        {"const": "azul", "title": "Azul"},
                        {"const": "verde", "title": "Verde"},
                    ]},
                    "name": {"type": "string", "title": "Nome", "description": "Como no RG"},
                    "news": {"type": "boolean", "title": "Novidades", "default": true},
                },
                "required": ["age", "color", "name"],
            },
        }}}),
        json!({"response": "el-1"}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Cadastra"]);
    let mut shown = String::new();

    until(&mut err, &mut shown, "Idade (número inteiro): ").await;
    pty.type_keys(b"dez\r");
    until(&mut err, &mut shown, "inteiro\n").await;
    pty.type_keys(b"30\r2\r\rJo\xc3\xa3x\x7fo\r\r");
    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(
        lines(&shown),
        [
            "· o agente pergunta: Dados do cadastro",
            "  Idade (número inteiro): dez",
            "  responda com um número inteiro",
            "  Idade (número inteiro): 30",
            "    1. Azul",
            "    2. Verde",
            "  Cor (1-2): 2",
            "  Como no RG",
            "  Nome: ",
            "  o campo é obrigatório",
            "  Nome: Joãx\u{8} \u{8}o",
            "  Novidades (s/n, opcional) [s]: ",
        ]
    );
    assert_eq!(
        answer(&agent, &json!("el-1")),
        json!({"action": "accept", "content": {
            "age": 30, "color": "verde", "name": "João", "news": true,
        }})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_url_elicitation_shows_the_link_and_waits_for_the_confirmation() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        json!({"request": {"id": 3, "method": "elicitation/create", "params": {
            "sessionId": "sess-1",
            "mode": "url",
            "elicitationId": "login-1",
            "url": "https://example.com/login",
            "message": "Entre na sua conta",
        }}}),
        json!({"response": 3}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Entra"]);
    let mut shown = String::new();

    until(&mut err, &mut shown, "Esc cancela: ").await;
    pty.type_keys(b"\r");
    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(
        lines(&shown),
        [
            "· o agente pede que você abra uma página: Entre na sua conta",
            "  https://example.com/login",
            "  Enter confirma, n recusa, Esc cancela: ",
        ]
    );
    assert_eq!(answer(&agent, &json!(3)), json!({"action": "accept"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn with_json_a_terminal_does_not_ask_and_the_requests_go_cancelled() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"response": 7}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, err) = start(&cli, &agent, &pty, &["--json", "Testa"]);

    let (output, shown) = finish(child, err, String::new()).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(
        lines(&shown),
        ["· o agente pediu permissão: Rodar cargo test?; com --json, o pedido foi cancelado"]
    );
    assert_eq!(
        answer(&agent, &json!(7)),
        json!({"outcome": {"outcome": "cancelled"}})
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn ctrl_c_while_asking_gives_up_the_request_and_restores_the_terminal() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"response": 7}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();

    until(&mut err, &mut shown, "Esc cancela): ").await;
    pty.type_keys(b"\x03");
    let (output, shown) = finish(child, err, shown).await;

    // O pedido vai como `cancelled`, e o Ctrl-C chega ao processo como sempre: o turno é
    // cancelado, mesmo que o agente falso termine o turno sem atender o cancelamento.
    assert!(
        lines(&shown).contains(&"· cancelando o turno (outro Ctrl-C sai agora)"),
        "{shown}"
    );
    assert_eq!(output.status.code(), Some(130), "{shown}");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    assert_eq!(
        db.load_transcript(thread).unwrap().turns[0].turn.state,
        trama_core::TurnState::Cancelled
    );
    assert_eq!(
        answer(&agent, &json!(7)),
        json!({"outcome": {"outcome": "cancelled"}})
    );
    assert!(pty.is_restored(), "o terminal não voltou ao modo de antes");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_request_the_agent_withdraws_stops_being_asked_and_the_turn_ends() {
    let cli = Cli::new();
    let release = cli.dir.path().join("withdraw");
    let agent = ClaudeAgent::new(&script([
        json!({"request": {"id": "perm-1", "method": "session/request_permission", "params": {
            "sessionId": "sess-1",
            "title": "Rodar cargo test?",
            "options": [{"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"}],
        }}}),
        json!({"wait_for_file": release}),
        json!({"notify": {"method": "$/cancel_request", "params": {"requestId": "perm-1"}}}),
        json!({"response": "perm-1"}),
        chunk("msg-1", "Desisti."),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();
    until(&mut err, &mut shown, "Esc cancela): ").await;
    assert!(!pty.is_restored());
    std::fs::write(release, "").unwrap();

    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(0), "{shown}");
    assert_eq!(String::from_utf8(output.stdout).unwrap(), "Desisti.\n");
    assert_eq!(
        answer(&agent, &json!("perm-1")),
        json!({"outcome": {"outcome": "cancelled"}})
    );
    assert!(pty.is_restored(), "o terminal não voltou ao modo de antes");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_failure_while_asking_restores_the_terminal() {
    let cli = Cli::new();
    let release = cli.dir.path().join("exit");
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"wait_for_file": release}),
        json!({"exit": 3}),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();
    until(&mut err, &mut shown, "Esc cancela): ").await;
    assert!(!pty.is_restored());
    std::fs::write(release, "").unwrap();

    let (output, shown) = finish(child, err, shown).await;

    assert_eq!(output.status.code(), Some(1), "{shown}");
    assert!(pty.is_restored(), "o terminal não voltou ao modo de antes");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_request_does_not_hide_a_new_request_with_the_same_id() {
    let cli = Cli::new();
    let release = cli.dir.path().join("withdraw-and-reuse");
    let mut repeated = ask_permission();
    repeated["request"]["params"]["title"] = json!("Rodar de novo?");
    let agent = ClaudeAgent::new(&script([
        ask_permission(),
        json!({"wait_for_file": release}),
        json!({"notify": {"method": "$/cancel_request", "params": {"requestId": 7}}}),
        json!({"response": 7}),
        repeated,
        json!({"response": 7}),
        idle("end_turn"),
    ]));
    let pty = Pty::open();
    let (child, mut err) = start(&cli, &agent, &pty, &["Testa"]);
    let mut shown = String::new();
    until(&mut err, &mut shown, "Esc cancela): ").await;
    std::fs::write(release, "").unwrap();
    let mut repeated = String::new();
    until(&mut err, &mut repeated, "Rodar de novo?").await;
    until(&mut err, &mut repeated, "Esc cancela): ").await;
    pty.type_keys(b"2\r");
    shown.push_str(&repeated);
    let (output, shown) = finish(child, err, shown).await;
    assert_eq!(output.status.code(), Some(0), "{shown}");
    let answers: Vec<_> = agent
        .received()
        .into_iter()
        .filter(|message| message.get("method").is_none() && message["id"] == json!(7))
        .map(|message| message["result"].clone())
        .collect();
    assert_eq!(
        answers,
        [
            json!({"outcome": {"outcome": "cancelled"}}),
            json!({"outcome": {"outcome": "selected", "optionId": "reject"}}),
        ]
    );
    assert!(pty.is_restored());
}
