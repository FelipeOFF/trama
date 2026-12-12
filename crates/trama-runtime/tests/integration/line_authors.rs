//! Line authorship through the runtime (#209, L151, L163): a provider's edit tool and an ACP
//! agent's turn record their thread and turn on the lines they change, and the person's save from
//! the file editor during an open ACP turn stays the person's.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::Path;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish, tool_use_block};
use serde_json::json;
use trama_core::ThreadId;
use trama_runtime::{LineAuthor, ModelSpec, Prompt};

fn done() -> Reply {
    Reply::sse(
        message_start("msg_9", 10) + &text_block(0, &["Done."]) + &message_end("end_turn", 1),
    )
}

/// Who wrote each line: `-` without author, `you` for the person, `agent` for the thread.
async fn authors(env: &Env, path: &Path, thread: ThreadId) -> Vec<&'static str> {
    let current = fs::read_to_string(path).unwrap();
    env.runtime
        .line_authors(path.to_path_buf(), current)
        .await
        .unwrap()
        .into_iter()
        .map(|writer| match writer.map(|writer| writer.author) {
            None => "-",
            Some(LineAuthor::Person) => "you",
            Some(LineAuthor::Thread {
                thread: author,
                turn: Some(_),
            }) if author == thread => "agent",
            Some(other) => panic!("unexpected author {other:?}"),
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_edit_tool_of_a_provider_turn_authors_the_lines_it_changed() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let file = env.project().join("a.txt");
    fs::write(&file, "one\ntwo\nthree\n").unwrap();
    let checkout = env
        .runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .checkout
        .id;
    let edit = tool_use_block(
        0,
        "toolu_edit",
        "edit_file",
        &json!({ "path": "a.txt", "edits": [{ "old_string": "two", "new_string": "2\n2.5" }] }),
    );
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &edit + &message_end("tool_use", 5),
    ));
    server.reply(done());

    let handle = env
        .runtime
        .start_thread(checkout, Prompt::text("Edit"))
        .await
        .unwrap();
    let thread = handle.thread();
    finish(handle).await;

    assert_eq!(
        authors(&env, &file, thread).await,
        ["-", "agent", "agent", "-"]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persons_save_during_an_acp_turn_stays_hers_and_reaches_the_next_block() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    let file = env.project().join("a.txt");
    fs::create_dir_all(env.project()).unwrap();
    fs::write(&file, "one\ntwo\nthree\n").unwrap();
    let go = env.dir.path().join("go");
    let created = env.project().join("new.txt");
    // The agent changes the first line, then ends while the person's save still holds the lock.
    fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .write_file(&file, "ONE\ntwo\nthree\n")
        .wait_for_file(&go)
        .write_file(&created, "new\n")
        .idle("sess-1", "end_turn")
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let checkout = env
        .runtime
        .open_workspace(env.project())
        .await
        .unwrap()
        .opened
        .checkout
        .id;

    let handle = env
        .runtime
        .start_thread(
            checkout,
            Prompt::text("Hi").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap();
    let thread = handle.thread();
    common::wait_until("the agent's write", async || {
        fs::read_to_string(&file)
            .is_ok_and(|text| text.starts_with("ONE"))
            .then_some(())
    })
    .await;
    let saving = trama_tools::reserve(
        &env.project(),
        &env.project(),
        &trama_tools::CancellationToken::new(),
    )
    .unwrap();
    fs::write(&file, "ONE\ntwo\nTHREE\n").unwrap();
    fs::write(&go, "").unwrap();
    common::wait_until("the last write of the ACP turn", async || {
        fs::read_to_string(&created)
            .is_ok_and(|text| text == "new\n")
            .then_some(())
    })
    .await;
    let runtime = env.runtime.clone();
    let saved = file.clone();
    tokio::task::spawn_blocking(move || {
        runtime.record_person_write(
            saved,
            "ONE\ntwo\nthree\n".to_owned(),
            "ONE\ntwo\nTHREE\n".to_owned(),
        )
    })
    .await
    .unwrap()
    .unwrap();
    drop(saving);
    finish(handle).await;

    assert_eq!(authors(&env, &file, thread).await, ["agent", "-", "you"]);
    assert_eq!(authors(&env, &created, thread).await, ["agent"]);

    let next = env
        .runtime
        .prompt_thread(thread, Prompt::text("And now?"))
        .await
        .unwrap()
        .started()
        .unwrap();
    finish(next).await;
    let prompts = fake.params("session/prompt");
    let second = prompts[1]["prompt"][0]["text"].as_str().unwrap();
    let block = second
        .split_once("<external-edits>")
        .map_or_else(|| panic!("no block: {second}"), |(_, block)| block);
    assert!(block.contains("a.txt"), "{block}");
    assert!(!block.contains("new.txt"), "{block}");
}
