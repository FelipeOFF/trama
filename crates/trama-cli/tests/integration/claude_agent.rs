//! O `trama run` no Claude Agent de ponta a ponta: o binário com `TRAMA_HOME` temporário e o
//! agente ACP falso do `trama-acp` no `TRAMA_CLAUDE_ACP_EXECUTABLE`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{ClaudeAgent, chunk, idle, turn_start, update};
use common::{Cli, output, stderr, stdout};
use serde_json::{Value, json};
use tokio::process::Command;
use trama_core::{Effort, ModelRef};

/// O `trama run` no Claude Agent, sem nenhuma chave de provider no ambiente.
fn run(cli: &Cli, agent: &ClaudeAgent, args: &[&str]) -> Command {
    cli.claude_agent_on();
    let mut command = cli.bare();
    command
        .env("TRAMA_HOME", cli.instance())
        .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
        .args(["run", "--model", "claude-agent/default"])
        .args(args);
    command
}

fn script(steps: impl IntoIterator<Item = Value>) -> Value {
    let mut launch = turn_start();
    launch.extend(steps);
    json!([launch])
}

#[tokio::test(flavor = "multi_thread")]
async fn a_known_agent_that_is_off_refuses_the_run_without_installing_it() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&json!([]));

    let result = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
            .args(["run", "--model", "codex-acp/default", "Oi"]),
    )
    .await;

    assert_eq!(result.status.code(), Some(2), "a usage error");
    assert!(
        stderr(&result).contains("Turn on Codex in Settings to continue."),
        "{}",
        stderr(&result)
    );
    assert!(!cli.instance().join("agents/codex-acp").exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_agent_model_flag_overrides_invalid_settings_and_persists_its_effort() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([chunk("msg-1", "Olá"), idle("end_turn")]));
    std::fs::create_dir_all(cli.instance()).unwrap();
    std::fs::write(
        cli.instance().join("settings.json"),
        r#"{"model": "sem-provider", "agents": {"claude-agent": {"enabled": true}}}"#,
    )
    .unwrap();

    let result = output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
            .args(["run", "--model", "claude-agent/default[effort=high]", "Oi"]),
    )
    .await;

    assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
    assert_eq!(stdout(&result), "Olá\n");
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let threads = db.list_threads(workspace, false).unwrap();
    assert_eq!(threads.len(), 1);
    let transcript = db.load_transcript(threads[0].id).unwrap();
    assert_eq!(
        transcript.turns[0].turn.model,
        ModelRef {
            effort: Some(Effort::High),
            ..ModelRef::new("claude-agent", "default")
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_reply_of_the_agent_goes_to_stdout_and_its_tool_calls_to_stderr() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        chunk("msg-1", "Vou ler"),
        chunk("msg-1", " o arquivo."),
        update(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "title": "Ler main.rs",
            "status": "in_progress",
        })),
        update(json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "status": "completed",
        })),
        chunk("msg-2", "Pronto."),
        idle("end_turn"),
    ]));

    let run = output(&mut run(&cli, &agent, &["Lê o main.rs"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Vou ler o arquivo.\n\nPronto.\n");
    let lines: Vec<_> = stderr(&run)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(lines, ["· Ler main.rs"]);
    let prompts: Vec<_> = agent
        .received()
        .into_iter()
        .filter(|message| message["method"] == "session/prompt")
        .map(|message| common::without_path_prompt(&message["params"]["prompt"]))
        .collect();
    assert_eq!(prompts, [json!([{"type": "text", "text": "Lê o main.rs"}])]);
}

#[tokio::test(flavor = "multi_thread")]
async fn whole_messages_complete_and_correct_the_streamed_text_on_stdout() {
    let cli = Cli::new();
    let whole = |text: &str| {
        update(json!({
            "sessionUpdate": "agent_message", "messageId": "msg-1",
            "content": [{"type": "text", "text": text}],
        }))
    };
    let agent = ClaudeAgent::new(&script([
        chunk("msg-1", "Olá"),
        whole("Olá, mundo"),
        whole("Olá, mundo"),
        whole("Corrigido."),
        idle("end_turn"),
    ]));

    let result = output(&mut run(&cli, &agent, &["Oi"])).await;

    assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
    assert_eq!(stdout(&result), "Olá, mundo\n\nCorrigido.\n");
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_terminal_the_requests_of_the_agent_are_answered_cancelled() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        json!({"request": {"id": 7, "method": "session/request_permission", "params": {
            "sessionId": "sess-1",
            "title": "Rodar cargo test?",
            "options": [{"optionId": "allow-once", "name": "Permitir", "kind": "allow_once"}],
        }}}),
        json!({"response": 7}),
        json!({"request": {"id": "el-1", "method": "elicitation/create", "params": {
            "sessionId": "sess-1",
            "mode": "form",
            "message": "Preciso do seu nome",
            "requestedSchema": {"type": "object", "properties": {"name": {"type": "string"}}},
        }}}),
        json!({"response": "el-1"}),
        chunk("msg-1", "Não rodei."),
        idle("end_turn"),
    ]));

    let run = output(&mut run(&cli, &agent, &["Testa"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Não rodei.\n");
    let notes: Vec<_> = stderr(&run)
        .lines()
        .filter(|line| line.contains("o agente"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        notes,
        [
            "· o agente pediu permissão: Rodar cargo test?; sem terminal para responder, o pedido \
             foi cancelado",
            "· o agente perguntou: Preciso do seu nome; sem terminal para responder, o pedido foi \
             cancelado",
        ]
    );
    let answers: Vec<_> = agent
        .received()
        .into_iter()
        .filter(|message| message.get("method").is_none())
        .map(|message| (message["id"].clone(), message["result"].clone()))
        .collect();
    assert_eq!(
        answers,
        [
            (json!(7), json!({"outcome": {"outcome": "cancelled"}})),
            (json!("el-1"), json!({"action": "cancel"})),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_json_result_of_a_claude_agent_turn_has_no_usage() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([chunk("msg-1", "Olá"), idle("max_turn_requests")]));

    let run = output(&mut run(&cli, &agent, &["--json", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let result: Value = serde_json::from_str(&stdout(&run)).unwrap();
    assert_eq!(result["state"], "completed");
    assert_eq!(result["stop_reason"], "max_tokens");
    assert_eq!(result["usage"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unconfigured_test_agent_fails_locally_without_installing_anything() {
    let cli = Cli::new();
    cli.claude_agent_on();
    let result = common::output(cli.bare().env("TRAMA_HOME", cli.instance()).args([
        "run",
        "--model",
        "claude-agent/default",
        "Oi",
    ]))
    .await;
    assert_eq!(result.status.code(), Some(1), "{}", common::stderr(&result));
    assert!(common::stderr(&result).contains("agent-not-configured"));
    assert!(!cli.instance().join("agents").exists());
}
