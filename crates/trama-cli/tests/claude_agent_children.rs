//! Os subagentes do Claude Agent no binário (H11): o `trama run` mostra o progresso de cada thread
//! filha recuado no stderr, e o `trama thread` mostra a árvore de threads mãe e filhas.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

mod common;

use common::agent::{ClaudeAgent, chunk, idle, turn_start};
use common::{Cli, output, stderr, stdout};
use serde_json::{Value, json};

/// Um `session/update` da sessão `session`.
fn session_update(session: &str, update: Value) -> Value {
    json!({"notify": {
        "method": "session/update",
        "params": {"sessionId": session, "update": update},
    }})
}

/// O anúncio do subagente `child` pela sessão `session`, trabalhando, com o título.
fn subagent(session: &str, child: &str, title: &str) -> Value {
    session_update(
        session,
        json!({
            "sessionUpdate": "subagent_update", "sessionId": child, "title": title,
            "state": {"state": "running"},
        }),
    )
}

fn tool_call(session: &str, id: &str, title: &str) -> Value {
    session_update(
        session,
        json!({"sessionUpdate": "tool_call_update", "toolCallId": id, "title": title}),
    )
}

fn script(steps: impl IntoIterator<Item = Value>) -> Value {
    let mut launch = turn_start();
    launch.extend(steps);
    json!([launch])
}

/// O `trama run` no Claude Agent, sem nenhuma chave de provider no ambiente.
async fn run(cli: &Cli, agent: &ClaudeAgent, args: &[&str]) -> std::process::Output {
    output(
        cli.bare()
            .env("TRAMA_HOME", cli.instance())
            .env("TRAMA_CLAUDE_ACP_EXECUTABLE", agent.executable())
            .args(["run", "--model", "claude-agent/default"])
            .args(args),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn the_progress_of_each_subagent_shows_indented_under_whoever_opened_it() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        chunk("msg-1", "Vou delegar."),
        subagent("sess-1", "child-1", "Revisor"),
        session_update(
            "child-1",
            json!({
                "sessionUpdate": "agent_message_chunk", "messageId": "agent-9",
                "content": {"type": "text", "text": "Revisando o diff.\nTudo"},
            }),
        ),
        session_update(
            "child-1",
            json!({
                "sessionUpdate": "agent_message_chunk", "messageId": "agent-9",
                "content": {"type": "text", "text": " certo."},
            }),
        ),
        tool_call("child-1", "call-1", "Ler main.rs"),
        subagent("child-1", "child-2", "Neto"),
        tool_call("child-2", "call-2", "Rodar testes"),
        session_update(
            "sess-1",
            json!({
                "sessionUpdate": "subagent_update", "sessionId": "child-1",
                "state": {"state": "idle", "stopReason": "end_turn"},
            }),
        ),
        chunk("msg-2", "Pronto."),
        idle("end_turn"),
    ]));

    let result = run(&cli, &agent, &["Revise o diff"]).await;

    assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
    assert_eq!(stdout(&result), "Vou delegar.\n\nPronto.\n");
    let lines: Vec<_> = stderr(&result)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "· subagente: Revisor",
            "  Revisando o diff.",
            "  Tudo certo.",
            "  · Ler main.rs",
            "  · subagente: Neto",
            "    · Rodar testes",
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn with_json_the_subagents_show_their_tool_calls_without_their_text() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        subagent("sess-1", "child-1", "Revisor"),
        session_update(
            "child-1",
            json!({
                "sessionUpdate": "agent_message_chunk", "messageId": "agent-9",
                "content": {"type": "text", "text": "Revisando"},
            }),
        ),
        tool_call("child-1", "call-1", "Ler main.rs"),
        idle("end_turn"),
    ]));

    let result = run(&cli, &agent, &["--json", "Revise o diff"]).await;

    assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
    let shown: Value = serde_json::from_str(&stdout(&result)).unwrap();
    assert_eq!(shown["state"], "completed");
    let lines: Vec<_> = stderr(&result)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(lines, ["· subagente: Revisor", "  · Ler main.rs"]);
}

fn child_chunk(session: &str, message: &str, text: &str) -> Value {
    session_update(
        session,
        json!({
            "sessionUpdate": "agent_message_chunk", "messageId": message,
            "content": {"type": "text", "text": text},
        }),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn the_text_of_two_subagents_and_of_the_agent_never_share_a_line() {
    let cli = Cli::new();
    let agent = ClaudeAgent::new(&script([
        subagent("sess-1", "child-1", "Revisor"),
        session_update(
            "sess-1",
            json!({
                "sessionUpdate": "subagent_update", "sessionId": "child-2",
                "state": {"state": "running"},
            }),
        ),
        child_chunk("child-1", "agent-1", "Primeiro"),
        child_chunk("child-2", "agent-2", "Segundo"),
        child_chunk("child-2", "agent-3", "Outra mensagem\n"),
        child_chunk("child-1", "agent-1", " de novo"),
        chunk("msg-1", "Pronto."),
        idle("end_turn"),
    ]));

    let result = run(&cli, &agent, &["Revise"]).await;

    assert_eq!(result.status.code(), Some(0), "{}", stderr(&result));
    assert_eq!(stdout(&result), "Pronto.\n");
    let lines: Vec<_> = stderr(&result)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(
        lines,
        [
            "· subagente: Revisor",
            "· subagente",
            "  Primeiro",
            "  Segundo",
            "  Outra mensagem",
            "   de novo",
        ]
    );
}
