//! O checkout isolado pelo binário (#129): `trama run --checkout`, o `--continue` a partir da
//! pasta original, `trama thread isolate|merge|archive|unarchive|delete` e `trama checkout list|prune`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::PathBuf;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout, tool_use_block};
use serde_json::{Value, json};
use trama_core::ThreadId;

fn answer() -> Reply {
    Reply::sse(
        message_start("msg_2", 12) + &text_block(0, &["Pronto."]) + &message_end("end_turn", 1),
    )
}

fn editing(old: &str, new: &str) -> Reply {
    let input = json!({ "path": "a.txt", "edits": [{ "old_string": old, "new_string": new }] });
    Reply::sse(
        message_start("msg_1", 12)
            + &tool_use_block(0, "toolu_1", "edit_file", &input)
            + &message_end("tool_use", 5),
    )
}

fn scene() -> Cli {
    let cli = Cli::new();
    fs::write(cli.project().join("a.txt"), "um\n").unwrap();
    cli
}

/// Roda `trama run --json` com os argumentos e devolve a thread e o stderr.
async fn run(cli: &Cli, server: &TestServer, args: &[&str]) -> (ThreadId, String) {
    let mut all = vec!["run", "--json"];
    all.extend_from_slice(args);
    let ran = output(cli.trama(server).args(&all)).await;
    assert_eq!(ran.status.code(), Some(0), "{}", stderr(&ran));
    let result: Value = serde_json::from_str(stdout(&ran).lines().last().unwrap()).unwrap();
    (
        result["thread"].as_str().unwrap().parse().unwrap(),
        stderr(&ran),
    )
}

fn copy_of(cli: &Cli, thread: ThreadId) -> PathBuf {
    fs::canonicalize(cli.instance())
        .unwrap()
        .join("checkouts")
        .join(thread.to_string())
        .join("projeto")
}

#[tokio::test(flavor = "multi_thread")]
async fn run_with_checkout_isolated_works_in_a_copy_and_continue_finds_it_from_the_folder() {
    let server = TestServer::start().await;
    let cli = scene();
    server.reply(editing("um\n", "dois\n"));
    server.reply(answer());
    server.reply(answer());

    let (thread, warned) = run(&cli, &server, &["--checkout", "isolated", "mude"]).await;
    let (again, _) = run(&cli, &server, &["--continue", "de novo"]).await;

    assert!(
        warned.contains("aviso: a thread trabalha no checkout isolado em"),
        "{warned}"
    );
    assert_eq!(again, thread);
    let copy = copy_of(&cli, thread);
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "um\n"
    );

    let merged = output(
        cli.trama(&server)
            .args(["thread", "merge", &thread.to_string()]),
    )
    .await;

    assert_eq!(merged.status.code(), Some(0), "{}", stderr(&merged));
    assert!(
        stdout(&merged).contains("as edições da cópia entraram"),
        "{}",
        stdout(&merged)
    );
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "dois\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_thread_is_isolated_later_and_deleting_unmerged_work_asks_for_discard() {
    let server = TestServer::start().await;
    let cli = scene();
    server.reply(answer());
    server.reply(editing("um\n", "dois\n"));
    server.reply(answer());
    let (thread, _) = run(&cli, &server, &["oi"]).await;
    let id = thread.to_string();

    let isolated = output(cli.trama(&server).args(["thread", "isolate", &id])).await;

    assert_eq!(isolated.status.code(), Some(0), "{}", stderr(&isolated));
    let copy = PathBuf::from(stdout(&isolated).trim());
    assert_eq!(copy, copy_of(&cli, thread));
    run(&cli, &server, &["--thread", &id, "mude"]).await;

    let refused = output(cli.trama(&server).args(["thread", "delete", &id])).await;

    assert_eq!(refused.status.code(), Some(2), "{}", stderr(&refused));
    assert!(
        stderr(&refused).contains("--discard"),
        "{}",
        stderr(&refused)
    );
    assert!(copy.exists());

    let deleted = output(
        cli.trama(&server)
            .args(["thread", "delete", "--discard", &id]),
    )
    .await;

    assert_eq!(deleted.status.code(), Some(0), "{}", stderr(&deleted));
    assert!(!copy.exists());
    assert_eq!(
        fs::read_to_string(cli.project().join("a.txt")).unwrap(),
        "um\n"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn checkout_list_shows_the_copies_and_archive_and_prune_remove_them() {
    let server = TestServer::start().await;
    let cli = scene();
    server.reply(editing("um\n", "dois\n"));
    server.reply(answer());
    let (thread, _) = run(&cli, &server, &["--checkout", "isolated", "mude"]).await;
    let copy = copy_of(&cli, thread);

    let listed = output(cli.trama(&server).args(["checkout", "list"])).await;
    let json = output(cli.trama(&server).args(["checkout", "list", "--json"])).await;
    let pruned = output(cli.trama(&server).args(["checkout", "prune"])).await;

    let shown = stdout(&listed);
    assert!(
        shown.contains(&format!("pasta: {}", copy.display())),
        "{shown}"
    );
    assert!(
        shown.contains("falta mesclar: .: edições da cópia"),
        "{shown}"
    );
    let listed: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert!(listed[0]["size_bytes"].as_u64().unwrap() > 0);
    assert!(
        stdout(&pruned).contains("nenhum checkout isolado fora de uso"),
        "{}",
        stdout(&pruned)
    );

    let archived = output(
        cli.trama(&server)
            .args(["thread", "archive", &thread.to_string()]),
    )
    .await;

    assert_eq!(archived.status.code(), Some(0), "{}", stderr(&archived));
    assert!(!copy.exists());
    assert!(
        stderr(&archived).contains("trabalho não mesclado ficou guardado"),
        "{}",
        stderr(&archived)
    );
    let empty = output(cli.trama(&server).args(["checkout", "list"])).await;
    assert_eq!(stdout(&empty), "nenhum checkout isolado\n");

    let unarchived = output(
        cli.trama(&server)
            .args(["thread", "unarchive", &thread.to_string()]),
    )
    .await;

    assert_eq!(unarchived.status.code(), Some(0), "{}", stderr(&unarchived));
    assert_eq!(
        stdout(&unarchived),
        format!("thread unarchived: {thread}\n")
    );
    assert!(
        stderr(&unarchived).contains("checkout isolado em"),
        "{}",
        stderr(&unarchived)
    );
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), "dois\n");
}

/// Roda o git dos testes, sem a config de quem roda os testes.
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
async fn in_a_repository_the_list_shows_the_branch_and_a_merge_without_commit_fails() {
    let server = TestServer::start().await;
    let cli = scene();
    git(&cli.project(), &["init", "-q"]);
    git(&cli.project(), &["add", "a.txt"]);
    git(&cli.project(), &["commit", "-q", "-m", "inicio"]);
    fs::write(
        cli.home().join(".gitconfig"),
        "[user]\n\tname = Trama\n\temail = trama@example.invalid\n",
    )
    .unwrap();
    server.reply(answer());
    let (quiet, _) = run(&cli, &server, &["--checkout", "isolated", "oi"]).await;
    server.reply(editing("um\n", "dois\n"));
    server.reply(answer());
    let (busy, _) = run(&cli, &server, &["--checkout", "isolated", "mude"]).await;

    let listed = output(cli.trama(&server).args(["checkout", "list"])).await;
    let json = output(cli.trama(&server).args(["checkout", "list", "--json"])).await;
    let merged = output(
        cli.trama(&server)
            .args(["thread", "merge", &busy.to_string()]),
    )
    .await;

    let shown = stdout(&listed);
    assert!(shown.contains("  branch: . → trama/mude"), "{shown}");
    assert!(shown.contains("falta mesclar: nada"), "{shown}");
    let listed: Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(listed[0]["branches"][0]["path"], ".");
    assert_eq!(merged.status.code(), Some(1), "{}", stderr(&merged));
    assert!(
        stdout(&merged).contains("mudanças não commitadas: a.txt"),
        "{}",
        stdout(&merged)
    );

    let mut db = cli.db();
    for thread in [quiet, busy] {
        let version = db.thread(thread).unwrap().mutation_version;
        db.set_archived(thread, true, version).unwrap();
    }
    let kept = output(cli.trama(&server).args(["checkout", "prune"])).await;
    let discarded = output(cli.trama(&server).args(["checkout", "prune", "--discard"])).await;

    let kept = stdout(&kept);
    assert!(kept.contains("apagado: "), "{kept}");
    assert!(kept.contains("ficou: "), "{kept}");
    assert!(kept.contains("falta mesclar: .: 1 arquivo(s)"), "{kept}");
    let discarded = stdout(&discarded);
    assert!(discarded.contains("apagado: "), "{discarded}");
    assert!(
        discarded.contains("descartado: .: 1 arquivo(s)"),
        "{discarded}"
    );
}
