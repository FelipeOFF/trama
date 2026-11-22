//! Os hooks no `trama run` de ponta a ponta (I09, I19 do grill do M4b): o binário com
//! `TRAMA_HOME` e HOME temporários, um hook nas settings da instância e o servidor local
//! roteirizado no lugar da Anthropic.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout, tool_use_block};
use serde_json::json;

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_that_blocks_the_terminal_shows_on_stderr_and_stays_in_the_thread() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({ "command": "rm -rf build" }),
            )
            + &message_end("tool_use", 7),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 12)
            + &text_block(0, &["Não apaguei."])
            + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    let seen = cli.dir.path().join("ambiente");
    let hook = cli.dir.path().join("bloqueia.sh");
    fs::write(
        &hook,
        format!(
            "#!/bin/bash\n{{ echo \"${{ANTHROPIC_API_KEY:-sem chave}}\"; echo \"$HOME\"; }} > '{}'\n\
             echo 'rm é proibido' >&2\nexit 2\n",
            seen.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    fs::create_dir_all(cli.instance()).unwrap();
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "hooks": { "PreToolUse": [{
            "matcher": "Bash",
            "hooks": [{ "type": "command", "command": hook.display().to_string() }],
        }] } })
        .to_string(),
    )
    .unwrap();

    let run = output(cli.trama(&server).args(["run", "Apague o build"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Não apaguei.\n");
    let line = format!(
        "· hook PreToolUse em Bash `{}` bloqueou: rm é proibido",
        hook.display()
    );
    assert!(
        stderr(&run).lines().any(|shown| shown == line),
        "{}",
        stderr(&run)
    );
    assert_eq!(
        fs::read_to_string(&seen).unwrap(),
        format!("sem chave\n{}\n", cli.home().display())
    );
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id.to_string();
    let shown = output(cli.trama(&server).args(["thread", "show", &thread])).await;
    assert_eq!(shown.status.code(), Some(0), "{}", stderr(&shown));
    let recorded = format!(
        "[hook PreToolUse em Bash `{}` bloqueou: rm é proibido]",
        hook.display()
    );
    assert!(
        stdout(&shown).lines().any(|shown| shown == recorded),
        "{}",
        stdout(&shown)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_status_message_shows_on_stderr_and_the_async_hooks_still_running_die_with_trama_run() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "terminal", &json!({ "command": "echo oi" }))
            + &message_end("tool_use", 7),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 12)
            + &tool_use_block(0, "toolu_2", "terminal", &json!({ "command": "echo dois" }))
            + &message_end("tool_use", 7),
    ));
    server.reply(Reply::sse(
        message_start("msg_3", 12) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();
    let pid = cli.dir.path().join("pid");
    fs::create_dir_all(cli.instance()).unwrap();
    // A segunda chamada espera o hook em segundo plano da primeira começar.
    fs::write(
        cli.instance().join("settings.json"),
        json!({ "hooks": {
            "PreToolUse": [{ "matcher": "Bash", "hooks": [
                {
                    "type": "command",
                    "command": "true",
                    "statusMessage": "Conferindo o comando",
                    "if": "Bash(echo oi)",
                },
                {
                    "type": "command",
                    "command": format!("while [ ! -s '{}' ]; do sleep 0.05; done", pid.display()),
                    "if": "Bash(echo dois)",
                },
            ] }],
            "PostToolUse": [{ "matcher": "Bash", "hooks": [{
                "type": "command",
                "command": format!("echo $$ > '{}'; exec sleep 60", pid.display()),
                "async": true,
                "if": "Bash(echo oi)",
            }] }],
        } })
        .to_string(),
    )
    .unwrap();

    let run = output(cli.trama(&server).args(["run", "Diga oi"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert!(
        stderr(&run)
            .lines()
            .any(|line| line
                == "· hook PreToolUse em Bash `true` está rodando: Conferindo o comando"),
        "{}",
        stderr(&run)
    );
    let pid = fs::read_to_string(&pid).unwrap();
    let alive = || {
        std::process::Command::new("kill")
            .args(["-0", pid.trim()])
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    };
    let started = std::time::Instant::now();
    while alive() && started.elapsed() < common::PATIENCE {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert!(
        !alive(),
        "o hook em segundo plano {} sobreviveu ao trama run",
        pid.trim()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hook_the_agent_adds_shows_its_command_on_stderr_and_stays_in_the_thread() {
    let server = TestServer::start().await;
    let hook = json!([{
        "matcher": "Bash",
        "hooks": [{ "type": "command", "command": "echo hook-novo" }],
    }]);
    let set =
        json!({ "op": "set", "path": "/hooks/PreToolUse", "value": hook, "scope": "instance" });
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "trama_settings", &set)
            + &message_end("tool_use", 7),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 12) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 3),
    ));
    let cli = Cli::new();

    let run = output(cli.trama(&server).args(["run", "Acrescente um hook"])).await;

    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    let line = format!(
        "settings: hooks.PreToolUse mudou no arquivo da instância {}: {hook}",
        cli.instance().join("settings.json").display()
    );
    let shown = format!("· {line}");
    assert!(
        stderr(&run).lines().any(|each| each == shown),
        "{}",
        stderr(&run)
    );
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap()[0].id;
    let thread = db.list_threads(workspace, false).unwrap()[0].id.to_string();
    let listed = output(cli.trama(&server).args(["thread", "show", &thread])).await;
    let recorded = format!("[{line}]");
    assert!(
        stdout(&listed).lines().any(|each| each == recorded),
        "{}",
        stdout(&listed)
    );
}
