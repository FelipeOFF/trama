//! O `trama run` de ponta a ponta: o binário com `TRAMA_HOME` temporário contra o servidor local
//! roteirizado no lugar da Anthropic.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::anthropic::{
    api_error, block_start, block_stop, delta, message_end, message_start, text_block,
};
use common::{
    Cli, Ending, KEY, PATIENCE, Piece, Reply, TestServer, default_catalog, marker, output,
    output_with_stdin, stderr, stdout, tool_use_block,
};
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use trama_core::{ContentBlock, Role, StopReason, TurnState};

#[tokio::test(flavor = "multi_thread")]
async fn the_reply_goes_to_stdout_and_a_completed_turn_exits_with_zero() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Olá", ", mundo"])
            + &message_end("end_turn", 7),
    ));
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá, mundo\n");
    assert_eq!(server.requests()[0].header("x-api-key"), Some(KEY));
    let db = cli.db();
    let workspaces = db.list_workspaces().unwrap();
    assert_eq!(workspaces.len(), 1);
    let threads = db.list_threads(workspaces[0].id, false).unwrap();
    assert_eq!(threads.len(), 1);
    let transcript = db.load_transcript(threads[0].id).unwrap();
    let record = &transcript.turns[0];
    assert_eq!(
        record.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let messages: Vec<_> = common::conversation(&record.messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text("Oi")),
            (Role::Assistant, text("Olá, mundo"))
        ]
    );
}

fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: text.to_owned(),
    }]
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_without_a_workspace_becomes_one_with_a_warning_and_is_reused_after() {
    let server = TestServer::start().await;
    for _ in 0..2 {
        server.reply(Reply::sse(
            message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
        ));
    }
    let cli = Cli::new();
    let inside = cli.project().join("src");
    std::fs::create_dir(&inside).unwrap();

    let first = output(cli.trama(&server).args(["run", "Oi"])).await;
    let second = output(
        cli.trama(&server)
            .args(["run", "De novo"])
            .current_dir(&inside),
    )
    .await;

    assert_eq!(first.status.code(), Some(0), "{}", stderr(&first));
    assert!(
        stderr(&first).contains("workspace novo"),
        "{}",
        stderr(&first)
    );
    assert!(marker(&cli.project()).is_file());
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    assert!(
        !stderr(&second).contains("workspace novo"),
        "{}",
        stderr(&second)
    );
    let db = cli.db();
    let workspaces = db.list_workspaces().unwrap();
    assert_eq!(workspaces.len(), 1);
    assert_eq!(db.list_threads(workspaces[0].id, false).unwrap().len(), 2);
}

fn hello() -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Olá", ", mundo"])
            + &message_end("end_turn", 7),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_standalone_run_leaves_its_turn_summary_in_the_database() {
    let server = TestServer::start().await;
    server.reply(hello());
    let summary = "The user said hello, and the agent greeted them.";
    server.summary_reply(Reply::sse(
        message_start("msg_summary", 12) + &text_block(0, &[summary]) + &message_end("end_turn", 7),
    ));
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "--json", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let result: Value = serde_json::from_str(&stdout(&run)).unwrap();
    let thread = result["thread"].as_str().unwrap().parse().unwrap();
    let transcript = cli.db().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].summary.as_deref(), Some(summary));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_text_reaches_stdout_while_the_reply_is_still_arriving() {
    let server = TestServer::start().await;
    let rest = std::sync::Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(0, json!({ "type": "text", "text": "" }))
                + &delta(0, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .then(Piece::Wait(std::sync::Arc::clone(&rest)))
        .then(Piece::Bytes(
            (delta(0, json!({ "type": "text_delta", "text": ", mundo" }))
                + &block_stop(0)
                + &message_end("end_turn", 7))
                .into_bytes(),
        )),
    );
    let cli = Cli::new();
    let mut child = cli.trama(&server).args(["run", "Oi"]).spawn().unwrap();
    let mut out = child.stdout.take().unwrap();

    let mut early = Vec::new();
    tokio::time::timeout(PATIENCE, async {
        while !String::from_utf8_lossy(&early).contains("Olá") {
            let mut piece = [0; 64];
            let read = out.read(&mut piece).await.unwrap();
            assert_ne!(read, 0, "o stdout fechou antes do texto");
            early.extend_from_slice(&piece[..read]);
        }
    })
    .await
    .expect("o texto não chegou ao stdout");
    rest.notify_one();
    let mut later = Vec::new();
    out.read_to_end(&mut later).await.unwrap();
    let status = child.wait().await.unwrap();

    assert_eq!(String::from_utf8(early).unwrap(), "Olá");
    assert_eq!(String::from_utf8(later).unwrap(), ", mundo\n");
    assert_eq!(status.code(), Some(0));
}

#[tokio::test(flavor = "multi_thread")]
async fn without_trama_home_the_instance_is_dot_trama_in_the_home_folder() {
    let server = TestServer::start().await;
    server.always("GET", "/v1/models", default_catalog());
    server.reply(hello());
    let cli = Cli::new();

    let run = output(
        cli.bare()
            .env("ANTHROPIC_API_KEY", KEY)
            .env("ANTHROPIC_BASE_URL", server.base_url())
            .args(["run", "Oi"]),
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(cli.home().join(".trama").join("trama.db").is_file());
    assert!(!cli.instance().exists());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_exits_with_one_and_shows_the_category_and_the_message() {
    let server = TestServer::start().await;
    server.reply(api_error(401, "authentication_error", "invalid x-api-key"));
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(1));
    assert_eq!(stdout(&run), "");
    assert!(
        stderr(&run).contains("erro: authentication: API Error: 401 invalid x-api-key"),
        "{}",
        stderr(&run)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn json_prints_only_the_result_of_the_turn_at_the_end() {
    let server = TestServer::start().await;
    server.reply(hello());
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "--json", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let out = stdout(&run);
    assert_eq!(out.lines().count(), 1, "{out}");
    let result: Value = serde_json::from_str(&out).unwrap();
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id;
    let turn = db.load_transcript(thread).unwrap().turns[0].turn.id;
    assert_eq!(
        result,
        json!({
            "thread": thread.to_string(),
            "turn": turn.to_string(),
            "state": "completed",
            "stop_reason": "end_turn",
            "failure": null,
            "usage": {
                "input": 12, "output": 7, "cache_read": 0, "cache_write": 0,
                "cache_write_5m": 0, "cache_write_1h": 0,
            },
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_comes_from_stdin_when_it_is_not_an_argument() {
    let server = TestServer::start().await;
    server.reply(hello());
    let cli = Cli::new();

    let run = output_with_stdin(
        cli.trama(&server).arg("run"),
        "Um prompt\nlongo pelo pipe\n",
    )
    .await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(
        common::without_checkout_path(&server.requests()[0].json())["messages"][0]["content"][0]["text"],
        "Um prompt\nlongo pelo pipe\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn usage_errors_exit_with_two_without_reaching_the_provider() {
    let server = TestServer::start().await;
    let cli = Cli::new();

    let empty = output_with_stdin(cli.trama(&server).arg("run"), "  \n").await;
    let unknown = output(cli.trama(&server).args(["run", "--nao-existe", "Oi"])).await;
    let missing = output(&mut cli.trama(&server)).await;

    for run in [&empty, &unknown, &missing] {
        assert_eq!(run.status.code(), Some(2), "{}", stderr(run));
        assert_eq!(stdout(run), "");
    }
    assert!(
        stderr(&empty).contains("o prompt está vazio"),
        "{}",
        stderr(&empty)
    );
    assert!(server.requests().is_empty());
    assert!(
        !cli.instance().exists(),
        "um erro de uso não abre a instância"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_directory_that_cannot_be_a_workspace_exits_with_one_and_the_reason() {
    let server = TestServer::start().await;
    let cli = Cli::new();
    std::fs::create_dir(cli.project().join(".git")).unwrap();
    let inside = cli.project().join("src");
    std::fs::create_dir(&inside).unwrap();

    let run = output(cli.trama(&server).args(["run", "Oi"]).current_dir(&inside)).await;

    assert_eq!(run.status.code(), Some(1));
    assert!(
        stderr(&run).contains("abra a raiz do repositório"),
        "{}",
        stderr(&run)
    );
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn thinking_and_new_attempts_go_to_stderr_in_short_lines() {
    let server = TestServer::start().await;
    server.reply(
        Reply::sse(
            message_start("msg_1", 12)
                + &block_start(
                    0,
                    json!({ "type": "thinking", "thinking": "", "signature": "" }),
                )
                + &delta(0, json!({ "type": "thinking_delta", "thinking": "Penso" }))
                + &delta(
                    0,
                    json!({ "type": "signature_delta", "signature": "assinatura" }),
                )
                + &block_stop(0)
                + &block_start(1, json!({ "type": "text", "text": "" }))
                + &delta(1, json!({ "type": "text_delta", "text": "Olá" })),
        )
        .ending(Ending::Cut),
    );
    server.reply(hello());
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Olá\nOlá, mundo\n");
    let notes: Vec<_> = stderr(&run)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], "· pensando…");
    assert!(
        notes[1].starts_with("· nova tentativa (1) em 0,2 s: "),
        "{notes:?}"
    );
}

/// O pedido de uma tool seguido do fim da resposta com `tool_use`.
fn calls(tool: &str, input: &Value) -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Vou ler."])
            + &tool_use_block(1, "toolu_1", tool, input)
            + &message_end("tool_use", 7),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn each_tool_gets_a_short_line_on_stderr_while_the_reply_goes_to_stdout() {
    let server = TestServer::start().await;
    server.reply(calls("read_file", &json!({ "path": "notas.txt" })));
    server.reply(hello());
    let cli = Cli::new();
    std::fs::write(cli.project().join("notas.txt"), "oi\n").unwrap();

    let run = output(cli.trama(&server).args(["run", "Leia as notas"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Vou ler.\nOlá, mundo\n");
    let notes: Vec<_> = stderr(&run)
        .lines()
        .filter(|line| !line.contains("workspace novo"))
        .map(str::to_owned)
        .collect();
    assert_eq!(notes, ["· read_file notas.txt"]);
    assert_eq!(
        common::without_checkout_path(&server.requests()[1].json())["messages"][2]["content"][0]["content"],
        "     1\toi\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_terminal_command_never_receives_the_provider_credentials() {
    let server = TestServer::start().await;
    server.reply(calls(
        "terminal",
        &json!({ "command": "printenv ANTHROPIC_API_KEY || echo ausente; printenv TYPESAFE_API_KEY || echo ausente2" }),
    ));
    server.reply(hello());
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Confere o ambiente"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let result = common::without_checkout_path(&server.requests()[1].json())["messages"][2]["content"][0]["content"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(result.contains("ausente\nausente2"), "{result}");
    assert!(!result.contains("chave-de-teste"), "{result}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_process_exits_after_refusing_a_fifo_without_waiting_for_a_writer() {
    let server = TestServer::start().await;
    server.reply(calls("read_file", &json!({ "path": "fila" })));
    server.reply(hello());
    let cli = Cli::new();
    let fifo = cli.project().join("fila");
    let made = std::process::Command::new("mkfifo")
        .arg(&fifo)
        .status()
        .unwrap();
    assert!(made.success(), "mkfifo falhou");

    let run = output(cli.trama(&server).args(["run", "Leia a fila"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Vou ler.\nOlá, mundo\n");
    assert_eq!(
        common::without_checkout_path(&server.requests()[1].json())["messages"][2]["content"][0]["content"],
        "`fila` cannot be read: only regular files can be read"
    );
    assert_eq!(
        common::without_checkout_path(&server.requests()[1].json())["messages"][2]["content"][0]["is_error"],
        true
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_system_prompt_takes_the_personal_rules_from_trama_home_and_home_before_the_project() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1),
    ));
    let cli = Cli::new();
    std::fs::create_dir(cli.instance()).unwrap();
    std::fs::write(cli.instance().join("AGENTS.md"), "Regra da instância.").unwrap();
    std::fs::create_dir(cli.home().join(".claude")).unwrap();
    std::fs::write(cli.home().join(".claude/CLAUDE.md"), "Regra do Claude.").unwrap();
    std::fs::write(cli.project().join("AGENTS.md"), "Regra do projeto.").unwrap();

    let run = output(cli.trama(&server).args(["run", "Oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let body = common::without_checkout_path(&server.requests()[0].json());
    // Com o cache do prompt da Anthropic, o system vai num bloco só, com o marcador.
    let system = body["system"][0]["text"].as_str().unwrap();
    let position = |text: &str| {
        system
            .find(text)
            .unwrap_or_else(|| panic!("{text}: {system}"))
    };
    assert!(position("Regra da instância.") < position("Regra do Claude."));
    assert!(position("Regra do Claude.") < position("Regra do projeto."));
}
