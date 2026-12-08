//! The tree's state at the start and at the end of each turn (#205, L147, L172): a provider turn
//! and an ACP agent's turn sync the thread's checkout before their tools and at their end, and
//! record the state of its tree, tied to the turn, so the file pane can show a file as it was
//! before the thread's last turn.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use std::fs;
use std::path::PathBuf;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::json;
use trama_core::ThreadId;
use trama_db::{Db, FileContent, TurnMoment};
use trama_runtime::{ModelSpec, Prompt};

/// The file at `relative` in the thread's checkout, by the path the database keeps for it.
fn path_in(db: &Db, thread: ThreadId, relative: &str) -> PathBuf {
    let checkout = db.thread(thread).unwrap().checkout_id;
    db.checkout(checkout).unwrap().root.join(relative)
}

#[tokio::test(flavor = "multi_thread")]
async fn a_provider_turn_records_the_tree_as_it_was_before_its_tools() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("notes.txt"), "before\n").unwrap();
    let edit = json!({
        "path": "notes.txt",
        "edits": [{ "old_string": "before", "new_string": "after" }],
    });
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "toolu_1", "edit_file", &edit)
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    ));

    let handle = env.start("Edit the notes").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;
    fs::write(env.project().join("notes.txt"), "the person's\n").unwrap();

    let db = env.other_connection();
    let file = db
        .file_before_last_turn(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .expect("the provider turn recorded no state of the tree");
    assert_eq!(file.turn, outcome.turn.id);
    assert_eq!(file.content, Some(FileContent::Text("before\n".to_owned())));
    let versions = db.turn_versions(outcome.turn.id).unwrap();
    let moments: Vec<_> = versions.iter().map(|version| version.moment).collect();
    assert_eq!(moments, [TurnMoment::Start, TurnMoment::End]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_turn_records_the_tree_as_it_was_before_the_agent_wrote() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    let file = env.project().join("notes.txt");
    fs::write(&file, "before\n").unwrap();
    fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .write_file(&file, "done\n")
        .idle("sess-1", "end_turn")]);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Write the notes").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;
    fs::write(&file, "the person's\n").unwrap();

    let db = env.other_connection();
    let recorded = db
        .file_before_last_turn(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .expect("the ACP turn recorded no state of the tree");
    assert_eq!(recorded.turn, outcome.turn.id);
    assert_eq!(
        recorded.content,
        Some(FileContent::Text("before\n".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_turn_records_start_and_end_when_opening_the_session_fails() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    let file = env.project().join("notes.txt");
    fake.script([Script::handshake()
        .expect("session/new")
        .write_file(&file, "while opening the session\n")
        .fail(-32603, "cannot open session")]);
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    fs::write(&file, "before\n").unwrap();

    let handle = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Look around").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(matches!(
        outcome.turn.state,
        trama_core::TurnState::Failed { .. }
    ));
    let db = env.other_connection();
    let versions = db.turn_versions(outcome.turn.id).unwrap();
    let moments: Vec<_> = versions.iter().map(|version| version.moment).collect();
    assert_eq!(moments, [TurnMoment::Start, TurnMoment::End]);
    assert_ne!(versions[0].state, versions[1].state);
    let recorded = db
        .file_before_last_turn(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .unwrap();
    assert_eq!(
        recorded.content,
        Some(FileContent::Text("before\n".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_in_an_isolated_copy_records_the_copy_as_it_was_before_the_turn() {
    use crate::isolation::{Scene, done, editing, isolated};

    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "one\n").unwrap();
    scene.server.reply(editing("a.txt", "one\n", "two\n"));
    scene.server.reply(done());

    let (thread, _) = scene.run(Prompt::text("change a.txt")).await;
    let copy = scene.copy(thread).await;
    fs::write(copy.join("a.txt"), "the person's\n").unwrap();

    let db = scene.env.other_connection();
    let recorded = db
        .file_before_last_turn(thread, &copy.join("a.txt"))
        .unwrap()
        .expect("the turn recorded no state of the copy");
    assert_eq!(
        recorded.content,
        Some(FileContent::Text("one\n".to_owned()))
    );
    assert_eq!(
        db.file_before_last_turn(thread, &scene.project().join("a.txt"))
            .unwrap(),
        None,
        "the original folder is not the thread's"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_start_of_an_isolated_turn_keeps_protected_edits_out_of_the_tree() {
    use crate::isolation::{Scene, done, isolated};
    let scene = Scene::new(isolated()).await;
    fs::write(scene.project().join("a.txt"), "plain\n").unwrap();
    scene.server.reply(done());
    let (thread, _) = scene.run(Prompt::text("Look at a.txt")).await;
    let copy = scene.copy(thread).await;
    let protected = "synthetic_secret_33516632581";
    fs::write(copy.join(".env"), format!("API_TOKEN={protected}\n")).unwrap();
    fs::write(copy.join("a.txt"), protected).unwrap();
    scene.server.reply(done());

    let sent = scene
        .env
        .runtime
        .prompt_thread(thread, Prompt::text("Look again"))
        .await
        .unwrap();
    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("the second turn did not start");
    };
    let (_, outcome) = finish(handle).await;

    let db = scene.env.other_connection();
    assert!(db.turn_versions(outcome.turn.id).unwrap().is_empty());
    assert_eq!(fs::read_to_string(copy.join("a.txt")).unwrap(), protected);
    assert_eq!(
        db.file_before_last_turn(thread, &copy.join("a.txt"))
            .unwrap(),
        None,
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_starts_from_the_persons_edits_since_the_turn_before() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    fs::write(env.project().join("notes.txt"), "first\n").unwrap();
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &text_block(0, &["Seen."]) + &message_end("end_turn", 1),
    ));
    let handle = env.start("Look at the notes").await;
    let thread = handle.thread();
    finish(handle).await;
    fs::write(env.project().join("notes.txt"), "the person's\n").unwrap();
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_block(0, &["Again."]) + &message_end("end_turn", 1),
    ));

    let sent = env
        .runtime
        .prompt_thread(thread, Prompt::text("Look again"))
        .await
        .unwrap();
    let trama_runtime::Sent::Started(handle) = sent else {
        panic!("the prompt did not open a turn");
    };
    let (_, outcome) = finish(handle).await;

    let db = env.other_connection();
    let before = db
        .file_before_last_turn(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .expect("the second turn recorded no state at its start");
    assert_eq!(before.turn, outcome.turn.id);
    assert_eq!(
        before.content,
        Some(FileContent::Text("the person's\n".to_owned()))
    );
    let checkout = db.thread(thread).unwrap().checkout_id;
    let base = env
        .runtime
        .before_last_turn(thread, checkout)
        .await
        .unwrap();
    assert_eq!(base.map(|version| version.state), Some(before.state));
}
