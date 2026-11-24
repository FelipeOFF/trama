//! O workspace virtual pelo binário (#131, K32, K34 e K35): `trama workspace create` com os
//! membros, `trama run` num membro, `--only-here` e o membro principal fixo no `--continue`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use common::anthropic::{message_end, message_start, text_block};
use common::{Cli, Reply, TestServer, output, stderr, stdout};

fn answer() -> Reply {
    Reply::sse(message_start("msg_1", 12) + &text_block(0, &["Oi"]) + &message_end("end_turn", 1))
}

/// Os dois membros: `trama`, com git, e `api`, sem.
fn members(cli: &Cli) -> (PathBuf, PathBuf) {
    let base = fs::canonicalize(cli.dir.path()).unwrap();
    let trama = base.join("Projects/trama");
    fs::create_dir_all(&trama).unwrap();
    let status = StdCommand::new("git")
        .args(["init", "-q"])
        .current_dir(&trama)
        .status()
        .unwrap();
    assert!(status.success());
    let api = base.join("work/api");
    fs::create_dir_all(&api).unwrap();
    (trama, api)
}

async fn create(cli: &Cli, server: &TestServer, trama: &Path, api: &Path) {
    let created = output(cli.trama(server).args([
        "workspace".to_owned(),
        "create".to_owned(),
        "espalhado".to_owned(),
        format!("trama={}", trama.display()),
        format!("api={}", api.display()),
    ]))
    .await;
    assert_eq!(created.status.code(), Some(0), "{}", stderr(&created));
    let shown = stdout(&created);
    assert!(shown.contains("workspace virtual: espalhado"), "{shown}");
    assert!(
        shown.contains(&format!("membro: api → {}", api.display())),
        "{shown}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn run_in_a_member_opens_the_virtual_workspace_with_the_member_as_primary() {
    let server = TestServer::start().await;
    server.reply(answer());
    server.reply(answer());
    server.reply(answer());
    let cli = Cli::new();
    let (trama, api) = members(&cli);
    create(&cli, &server, &trama, &api).await;

    // O principal é o `trama`, que não é o primeiro pelo apelido: o padrão sem principal gravado
    // seria o `api`, e o teste distingue os dois.
    let whole = output(cli.trama(&server).current_dir(&trama).args(["run", "Oi"])).await;
    let here = output(
        cli.trama(&server)
            .current_dir(&api)
            .args(["run", "--only-here", "Oi"]),
    )
    .await;
    let again = output(
        cli.trama(&server)
            .current_dir(&api)
            .args(["run", "--continue", "De novo"]),
    )
    .await;

    for run in [&whole, &here, &again] {
        assert_eq!(run.status.code(), Some(0), "{}", stderr(run));
    }
    let db = cli.db();
    let workspace = db.list_workspaces().unwrap().remove(0);
    let members = db.members(workspace.id).unwrap();
    let (api_member, trama_member) = (&members[0], &members[1]);
    let threads = db.list_threads(workspace.id, false).unwrap();
    assert_eq!(threads.len(), 2);
    let root = db.workspace_root(workspace.id).unwrap().unwrap();
    let at_root: Vec<_> = threads
        .iter()
        .filter(|thread| db.thread_scope(thread.id).unwrap().root == root)
        .collect();
    assert_eq!(at_root.len(), 1);
    let scope = db.thread_scope(at_root[0].id).unwrap();
    assert_eq!(
        scope.primary,
        Some(trama_member.checkout),
        "o principal fica gravado"
    );
    assert_eq!(scope.primary().unwrap().checkout, trama_member.checkout);
    assert_ne!(scope.members[0].checkout, trama_member.checkout);
    assert_eq!(scope.members.len(), 2);
    let transcript = db.load_transcript(at_root[0].id).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    let only = threads
        .iter()
        .find(|thread| thread.id != at_root[0].id)
        .unwrap();
    assert_eq!(only.checkout_id, api_member.checkout);
}
