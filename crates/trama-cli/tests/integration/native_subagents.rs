//! The native subagents from `trama run` (#184): a run whose agent spawns a subthread waits for
//! the child's work and for the turn its report opens in the parent before it leaves.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;

use common::anthropic::{message_end, message_start, text_block};
use common::server::is_title_request;
use common::{Cli, Recorded, Reply, TestServer, output, stderr, stdout, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, Role, ThreadId};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_2", 12) + &text_block(0, &[text]) + &message_end("end_turn", 1))
}

/// Whether the request is the child's or opens the turn of its report in the parent.
fn beside(request: &Recorded) -> bool {
    let body = String::from_utf8_lossy(&request.body);
    is_title_request(request)
        || body.contains("## Subthread")
        || body.contains("\"text\":\"<subagent-completion")
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let mut command = std::process::Command::new("git");
    for (name, _) in std::env::vars_os() {
        if name.to_string_lossy().starts_with("GIT_") {
            command.env_remove(name);
        }
    }
    let status = command
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.invalid",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

#[tokio::test(flavor = "multi_thread")]
async fn run_waits_for_the_subthread_and_the_turn_its_report_opens_in_the_parent() {
    let server = TestServer::start().await;
    let cli = native_workspace();
    server.side(beside, answer("Child done."));
    server.reply(spawn());
    server.reply(answer("Delegated."));

    let ran = output(cli.trama(&server).args(["run", "--json", "delegate"])).await;

    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let result: Value = serde_json::from_str(stdout(&ran).lines().last().unwrap()).unwrap();
    let parent: ThreadId = result["thread"].as_str().unwrap().parse().unwrap();
    let transcript = cli.db().load_transcript(parent).unwrap();
    assert!(
        transcript
            .turns
            .iter()
            .all(|record| record.turn.state.is_final())
    );
    let reported = transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .filter(|message| message.role == Role::User)
        .flat_map(|message| &message.content)
        .any(|block| {
            matches!(block, ContentBlock::Text { text }
                if text.starts_with("<subagent-completion") && text.contains("Child done."))
        });
    assert!(reported, "{transcript:?}");
}

fn native_workspace() -> Cli {
    let cli = Cli::new();
    fs::write(cli.project().join("a.txt"), "um\n").unwrap();
    git(&cli.project(), &["init", "-q"]);
    git(&cli.project(), &["add", "a.txt"]);
    git(&cli.project(), &["commit", "-q", "-m", "inicio"]);
    fs::write(
        cli.home().join(".gitconfig"),
        "[user]\n\tname = Trama\n\temail = trama@example.invalid\n",
    )
    .unwrap();
    cli
}

fn spawn() -> Reply {
    Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(
                0,
                "toolu_1",
                "spawn_subthread",
                &json!({ "prompt": "Audit.", "title": "Audit" }),
            )
            + &message_end("tool_use", 5),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn run_without_an_app_resolves_a_subthreads_confirmation() {
    let server = TestServer::start().await;
    let cli = native_workspace();
    server.side(
        |request| {
            let body = String::from_utf8_lossy(&request.body);
            is_title_request(request)
                || (body.contains("## Subthread") && !body.contains("merge_request"))
        },
        Reply::sse(
            message_start("msg_merge", 12)
                + &tool_use_block(0, "merge_request", "merge_checkout", &json!({}))
                + &message_end("tool_use", 5),
        ),
    );
    server.reply(spawn());
    for _ in 0..3 {
        server.reply(answer("Done."));
    }
    let ran = output(cli.trama(&server).args(["run", "--json", "delegate"])).await;

    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    assert!(server.requests().iter().any(|request| {
        let body = request.json();
        body["messages"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|message| message["content"].as_array().into_iter().flatten())
            .any(|block| block["tool_use_id"] == "merge_request" && block["is_error"] == true)
    }));
}
