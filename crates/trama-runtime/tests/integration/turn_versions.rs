//! The tree's state at the end of each turn (#205, L147): the end of a provider turn and of an ACP
//! agent's turn syncs the thread's checkout and records the state of its tree, tied to the turn,
//! so the file pane can show a file as the last turn left it.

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
use trama_db::{Db, FileContent};
use trama_runtime::{ModelSpec, Prompt};

/// The file at `relative` in the thread's checkout, by the path the database keeps for it.
fn path_in(db: &Db, thread: ThreadId, relative: &str) -> PathBuf {
    let checkout = db.thread(thread).unwrap().checkout_id;
    db.checkout(checkout).unwrap().root.join(relative)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_a_provider_turn_records_the_tree_as_the_turn_left_it() {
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
        .turn_file(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .expect("the provider turn recorded no state of the tree");
    assert_eq!(file.turn, outcome.turn.id);
    assert_eq!(file.content, Some(FileContent::Text("after\n".to_owned())));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_end_of_an_acp_turn_records_the_tree_as_the_turn_left_it() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    let file = env.project().join("notes.txt");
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
        .turn_file(thread, &path_in(&db, thread, "notes.txt"))
        .unwrap()
        .expect("the ACP turn recorded no state of the tree");
    assert_eq!(recorded.turn, outcome.turn.id);
    assert_eq!(
        recorded.content,
        Some(FileContent::Text("done\n".to_owned()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_in_an_isolated_copy_records_the_copy_as_the_turn_left_it() {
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
        .turn_file(thread, &copy.join("a.txt"))
        .unwrap()
        .expect("the turn recorded no state of the copy");
    assert_eq!(
        recorded.content,
        Some(FileContent::Text("two\n".to_owned()))
    );
    assert_eq!(
        db.turn_file(thread, &scene.project().join("a.txt"))
            .unwrap(),
        None,
        "the original folder is not the thread's"
    );
}
