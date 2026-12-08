//! Os subagentes do Claude Agent no binário (H11): o `trama run` mostra o progresso de cada thread
//! filha recuado no stderr, e o `trama thread` mostra a árvore de threads mãe e filhas.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::time::Duration;

use common::agent::{ClaudeAgent, chunk, idle, turn_start};
use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};
use serde_json::{Value, json};
use trama_core::external::SessionId;
use trama_core::{ModelRef, StopReason, ThreadId, TurnState};
use trama_db::{Db, TurnReply};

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
    cli.claude_agent_on();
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

/// Uma thread mãe, a filha e a neta, gravadas direto no banco, no workspace do projeto.
struct Family {
    root: ThreadId,
    child: ThreadId,
    grandchild: ThreadId,
}

/// Uma filha nova do subagente `session` da thread mãe.
fn child_of(db: &mut Db, parent: ThreadId, session: &str) -> ThreadId {
    let version = db.thread(parent).unwrap().mutation_version;
    db.child_thread(parent, &SessionId::new(session), version)
        .unwrap()
        .id
}

fn family(cli: &Cli) -> Family {
    std::fs::create_dir_all(cli.instance()).unwrap();
    let mut db = cli.db();
    let checkout = db.open_workspace(&cli.project()).unwrap().checkout.id;
    let root = db.create_thread(checkout, Some("Raiz")).unwrap().id;
    let child = child_of(&mut db, root, "child-1");
    let version = db.thread(child).unwrap().mutation_version;
    db.rename_thread(child, Some("Revisor"), version).unwrap();
    let grandchild = child_of(&mut db, child, "child-2");
    Family {
        root,
        child,
        grandchild,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_list_shows_each_child_indented_under_its_mother() {
    let cli = Cli::new();
    let Family {
        root,
        child,
        grandchild,
    } = family(&cli);
    std::thread::sleep(Duration::from_millis(5));
    let mut db = cli.db();
    let checkout = db.thread(root).unwrap().checkout_id;
    let other = db.create_thread(checkout, Some("Outra")).unwrap().id;

    let text = output(cli.auth().args(["thread", "list"])).await;
    let json = output(cli.auth().args(["thread", "list", "--json"])).await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    assert_eq!(
        stdout(&text),
        format!(
            "{other}  idle  Outra\n\
             {root}  idle  Raiz\n  \
             {child}  idle  Revisor\n    \
             {grandchild}  idle  (sem título)\n"
        )
    );
    let listed: Value = serde_json::from_str(&stdout(&json)).unwrap();
    let family: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|thread| (thread["id"].clone(), thread["parent"].clone()))
        .collect();
    assert_eq!(
        family,
        [
            (json!(other.to_string()), Value::Null),
            (json!(root.to_string()), Value::Null),
            (json!(child.to_string()), json!(root.to_string())),
            (json!(grandchild.to_string()), json!(child.to_string())),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_show_shows_the_tree_of_mothers_and_children_with_the_thread_marked() {
    let cli = Cli::new();
    let Family {
        root,
        child,
        grandchild,
    } = family(&cli);
    let child_arg = child.to_string();

    let text = output(cli.auth().args(["thread", "show", &child_arg])).await;
    let json = output(cli.auth().args(["thread", "show", "--json", &child_arg])).await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    assert_eq!(
        stdout(&text),
        format!(
            "thread {child} · Revisor · idle\n\
             \n\
             árvore:\n\
             {root} · Raiz · idle\n  \
             {child} · Revisor · idle  ← esta thread\n    \
             {grandchild} · (sem título) · idle\n"
        )
    );
    let shown: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(shown["thread"]["parent"], root.to_string());
    let tree = &shown["tree"];
    assert_eq!(tree["id"], root.to_string());
    assert_eq!(tree["title"], "Raiz");
    assert_eq!(tree["status"], "idle");
    assert_eq!(tree["children"][0]["id"], child.to_string());
    assert_eq!(tree["children"][0]["title"], "Revisor");
    assert_eq!(
        tree["children"][0]["children"][0]["id"],
        grandchild.to_string()
    );
    assert_eq!(tree["children"][0]["children"][0]["children"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_show_of_a_thread_without_children_has_no_tree_in_the_text() {
    let cli = Cli::new();
    let Family { root, .. } = family(&cli);
    let mut db = cli.db();
    let checkout = db.thread(root).unwrap().checkout_id;
    let alone = db.create_thread(checkout, Some("Sozinha")).unwrap().id;
    let alone_arg = alone.to_string();

    let text = output(cli.auth().args(["thread", "show", &alone_arg])).await;
    let json = output(cli.auth().args(["thread", "show", "--json", &alone_arg])).await;

    assert_eq!(stdout(&text), format!("thread {alone} · Sozinha · idle\n"));
    let shown: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(shown["thread"]["parent"], Value::Null);
    assert_eq!(shown["tree"]["id"], alone.to_string());
    assert_eq!(shown["tree"]["children"], json!([]));
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_goes_to_the_last_mother_thread_and_never_to_a_child() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Na mãe"]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    let Family { root, child, .. } = family(&cli);
    std::thread::sleep(Duration::from_millis(5));
    // A filha trabalhou por último: o turno dela é o prompt mais recente do checkout.
    let mut db = cli.db();
    let version = db.thread(child).unwrap().mutation_version;
    let turn = db
        .start_child_turn(child, &ModelRef::new("claude-agent", "default"), version)
        .unwrap();
    let version = db.thread(child).unwrap().mutation_version;
    let completed = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    db.close_turn(
        turn.id,
        Some(TurnReply::Append(Vec::new())),
        completed,
        None,
        version,
    )
    .unwrap();

    // Um agente que não existe: se o turno fosse para a filha, ele falharia sem subir nada.
    let run = output(
        cli.trama(&server)
            .env(
                "TRAMA_CLAUDE_ACP_EXECUTABLE",
                cli.dir.path().join("sem-agente"),
            )
            .args(["run", "--continue", "E agora?"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Na mãe\n");
    assert_eq!(db.load_transcript(root).unwrap().turns.len(), 1);
    assert_eq!(db.load_transcript(child).unwrap().turns.len(), 1);
}
