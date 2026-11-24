//! As threads que já existem pelo binário: `trama run --thread` e `--continue`, as recusas com o
//! motivo e `trama thread list|show`, com `TRAMA_HOME` temporário contra o servidor local.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{compaction_block, message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, output_with_stdin, stderr, stdout};
use serde_json::{Value, json};
use trama_core::ThreadId;

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

/// Roda `trama run --json` com o prompt e devolve a thread do resultado.
async fn new_thread(cli: &Cli, server: &TestServer, prompt: &str) -> ThreadId {
    let run = output(cli.trama(server).args(["run", "--json", prompt])).await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let result: Value = serde_json::from_str(&stdout(&run)).unwrap();
    result["thread"].as_str().unwrap().parse().unwrap()
}

/// As mensagens de texto de cada request ao provider, em ordem.
fn texts(request: &Value) -> Vec<String> {
    common::without_checkout_path(request)["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["content"][0]["text"].as_str().unwrap().to_owned())
        .collect()
}

/// Como o `thread show` mostra o bloco `<checkout-path>` do primeiro turno (K40).
fn path_block(cli: &Cli) -> String {
    let root = std::fs::canonicalize(cli.project()).unwrap();
    format!(
        "pessoa:\n<checkout-path>\nThis thread works in the checkout at {}. Relative paths start \
         there, and the terminal starts in it.\nThis notice supersedes earlier checkout-path \
         notices.\n</checkout-path>\n\n",
        root.display()
    )
}

fn archive(cli: &Cli, thread: ThreadId) {
    let mut db = cli.db();
    let version = db.thread(thread).unwrap().mutation_version;
    db.set_archived(thread, true, version).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_sends_the_prompt_to_that_thread_from_any_directory() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let cli = Cli::new();
    let thread = new_thread(&cli, &server, "Oi").await;
    let thread_arg = thread.to_string();

    let run = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread_arg, "De novo"])
            .current_dir(cli.home()),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Segunda\n");
    assert_eq!(
        texts(&server.requests()[1].json()),
        ["Oi", "Primeira", "De novo"]
    );
    let db = cli.db();
    assert_eq!(db.list_workspaces().unwrap().len(), 1);
    assert_eq!(db.load_transcript(thread).unwrap().turns.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_sends_the_prompt_from_stdin_to_the_last_thread_of_the_checkout() {
    let server = TestServer::start().await;
    for text in ["Um", "Dois", "Três"] {
        server.reply(answer(text));
    }
    let cli = Cli::new();
    new_thread(&cli, &server, "Primeira thread").await;
    let last = new_thread(&cli, &server, "Segunda thread").await;

    let run = output_with_stdin(cli.trama(&server).args(["run", "--continue"]), "E agora?").await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Três\n");
    assert_eq!(
        texts(&server.requests()[2].json()),
        ["Segunda thread", "Dois", "E agora?"]
    );
    assert_eq!(cli.db().load_transcript(last).unwrap().turns.len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn continue_without_a_thread_in_the_checkout_exits_with_one_and_creates_nothing() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "--continue", "Oi"])).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(
        stderr(&run).contains("nenhuma thread para continuar"),
        "{}",
        stderr(&run)
    );
    assert!(server.requests().is_empty());
    assert_eq!(cli.db().list_workspaces().unwrap(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_and_continue_together_are_a_usage_error() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let thread = ThreadId::new().to_string();

    let run = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread, "--continue", "Oi"]),
    )
    .await;
    let invalid = output(
        cli.trama(&server)
            .args(["run", "--thread", "nao-e-id", "Oi"]),
    )
    .await;

    for run in [&run, &invalid] {
        assert_eq!(run.status.code(), Some(2), "{}", stderr(run));
        assert_eq!(stdout(run), "");
    }
    assert!(server.requests().is_empty());
    assert!(!cli.instance().exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_archived_thread_refuses_the_prompt_and_exits_with_one_and_the_reason() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    let cli = Cli::new();
    let thread = new_thread(&cli, &server, "Oi").await;
    archive(&cli, thread);
    let thread_arg = thread.to_string();

    let run = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread_arg, "De novo"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(1));
    assert_eq!(
        stderr(&run),
        format!(
            "erro: a thread {thread} está arquivada e não aceita prompt até ser desarquivada\n"
        )
    );
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_whose_checkout_is_gone_refuses_the_prompt_with_the_path() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    let cli = Cli::new();
    let thread = new_thread(&cli, &server, "Oi").await;
    let root = cli.project().canonicalize().unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    let thread_arg = thread.to_string();

    let run = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread_arg, "De novo"])
            .current_dir(cli.home()),
    )
    .await;

    assert_eq!(run.status.code(), Some(1));
    let err = stderr(&run);
    assert!(err.contains(&root.display().to_string()), "{err}");
    assert!(err.contains("caminho novo"), "{err}");
    assert_eq!(server.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_list_shows_the_threads_of_the_workspace_newest_first_with_title_and_status() {
    let server = TestServer::start().await;
    server.reply(answer("Um"));
    server.reply(answer("Dois"));
    server.reply(answer("Três"));
    let cli = Cli::new();
    let older = new_thread(&cli, &server, "Um").await;
    let newer = new_thread(&cli, &server, "Dois").await;
    let archived = new_thread(&cli, &server, "Três").await;
    archive(&cli, archived);
    let mut db = cli.db();
    let version = db.thread(newer).unwrap().mutation_version;
    db.rename_thread(newer, Some("Conserta o login"), version)
        .unwrap();

    let text = output(cli.trama(&server).args(["thread", "list"])).await;
    let json = output(cli.trama(&server).args(["thread", "list", "--json"])).await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    assert_eq!(
        stdout(&text),
        format!("{newer}  idle  Conserta o login\n{older}  idle  (sem título)\n")
    );
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    let listed: Value = serde_json::from_str(&stdout(&json)).unwrap();
    let ids: Vec<_> = listed
        .as_array()
        .unwrap()
        .iter()
        .map(|thread| thread["id"].clone())
        .collect();
    assert_eq!(ids, [json!(newer.to_string()), json!(older.to_string())]);
    let first = &listed[0];
    assert_eq!(first["title"], "Conserta o login");
    assert_eq!(first["status"], "idle");
    assert_eq!(listed[1]["title"], Value::Null);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_list_outside_a_workspace_exits_with_one_without_creating_one() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["thread", "list"])).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(
        stderr(&run).contains("não está em nenhum workspace"),
        "{}",
        stderr(&run)
    );
    assert_eq!(cli.db().list_workspaces().unwrap(), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_show_prints_the_transcript_and_its_json() {
    let server = TestServer::start().await;
    server.reply(answer("Primeira"));
    server.reply(answer("Segunda"));
    let cli = Cli::new();
    let thread = new_thread(&cli, &server, "Oi").await;
    let thread_arg = thread.to_string();
    let again = output(
        cli.trama(&server)
            .args(["run", "--thread", &thread_arg, "De novo"]),
    )
    .await;
    assert_eq!(again.status.code(), Some(0), "{}", stderr(&again));

    let text = output(cli.trama(&server).args(["thread", "show", &thread_arg])).await;
    let json = output(
        cli.trama(&server)
            .args(["thread", "show", "--json", &thread_arg]),
    )
    .await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    let path = path_block(&cli);
    assert_eq!(
        stdout(&text),
        format!(
            "thread {thread} · (sem título) · idle\n\
             \n\
             ── turno 1 · completed · end_turn · anthropic/claude-opus-5-5\n\
             \n\
             pessoa:\nOi\n\
             \n\
             {path}\
             assistente:\nPrimeira\n\
             \n\
             ── turno 2 · completed · end_turn · anthropic/claude-opus-5-5\n\
             \n\
             pessoa:\nDe novo\n\
             \n\
             assistente:\nSegunda\n"
        )
    );
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    let shown: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(shown["thread"]["id"], thread.to_string());
    assert_eq!(shown["thread"]["status"], "idle");
    let turns = shown["turns"].as_array().unwrap();
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[1]["state"], "completed");
    assert_eq!(turns[1]["stop_reason"], "end_turn");
    assert_eq!(
        turns[1]["model"],
        json!({ "provider": "anthropic", "model": "claude-opus-5-5", "effort": null })
    );
    let messages: Vec<_> = turns[1]["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| json!({ "role": message["role"], "content": message["content"] }))
        .collect();
    assert_eq!(
        messages,
        [
            json!({ "role": "user", "content": [{ "type": "text", "text": "De novo" }] }),
            json!({ "role": "assistant", "content": [{ "type": "text", "text": "Segunda" }] }),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn thread_show_of_an_unknown_thread_exits_with_one() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    let thread = ThreadId::new().to_string();

    let run = output(cli.trama(&server).args(["thread", "show", &thread])).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(stderr(&run).contains("não existe"), "{}", stderr(&run));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_compacted_thread_shows_the_marker_in_run_and_in_thread_show() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &compaction_block(0, Some("Resumo da conversa."))
            + &text_block(1, &["Primeira"])
            + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    let run = output(cli.trama(&server).args(["run", "Oi"])).await;
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(
        stderr(&run).contains("· a thread foi compactada (nativa da Anthropic)"),
        "{}",
        stderr(&run)
    );
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let thread_arg = thread.to_string();

    let text = output(cli.trama(&server).args(["thread", "show", &thread_arg])).await;
    let json = output(
        cli.trama(&server)
            .args(["thread", "show", "--json", &thread_arg]),
    )
    .await;

    assert_eq!(text.status.code(), Some(0), "{}", stderr(&text));
    let path = path_block(&cli);
    assert_eq!(
        stdout(&text),
        format!(
            "thread {thread} · (sem título) · idle\n\
             \n\
             ── turno 1 · completed · end_turn · anthropic/claude-opus-5-5\n\
             \n\
             pessoa:\nOi\n\
             \n\
             {path}\
             ── compactação · nativa da Anthropic · os requests seguintes partem daqui\n\
             Resumo da conversa.\n\
             \n\
             assistente:\nPrimeira\n"
        )
    );
    let shown: Value = serde_json::from_str(&stdout(&json)).unwrap();
    let turn = &shown["turns"][0];
    let compactions = turn["compactions"].as_array().unwrap();
    assert_eq!(compactions.len(), 1);
    assert_eq!(compactions[0]["method"], "anthropic");
    assert_eq!(compactions[0]["summary"], "Resumo da conversa.");
    // A compactação vale até a última mensagem antes dela, o bloco `<checkout-path>` do turno.
    assert_eq!(compactions[0]["through"], turn["messages"][1]["id"]);
    assert!(compactions[0]["id"].is_string());
    assert!(compactions[0]["created_at"].is_i64());
}
