//! The projects attached to a thread (#150, L31), on the runtime's API: "Add Project to Thread"
//! attaches a folder under an alias, the tools reach it by the alias as a member of a virtual
//! workspace while other paths stay in the thread's checkout, the `<checkout-path>` notice at the
//! end of the context lists the attachments only when they change (ADR 0007), taking one out
//! drops it from the thread, and a fork keeps them.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Piece, Reply, TestServer, finish, tool_use_block};
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId};
use trama_db::DbError;
use trama_runtime::{InstanceEvent, Prompt, RuntimeError, Sent, TurnEvent, TurnHandle};

fn answer(text: &str) -> Reply {
    Reply::sse(message_start("msg_1", 10) + &text_block(0, &[text]) + &message_end("end_turn", 3))
}

fn started(sent: Sent) -> TurnHandle {
    match sent {
        Sent::Started(handle) => handle,
        Sent::Queued(_) => panic!("the prompt went to the queue"),
    }
}

/// Another project, outside the thread's checkout, with a file.
fn other_project(env: &Env, name: &str) -> PathBuf {
    let dir = fs::canonicalize(env.dir.path())
        .unwrap()
        .join("elsewhere")
        .join(name);
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(dir.join("README.md"), format!("{name} readme\n")).unwrap();
    fs::write(dir.join("src/lib.rs"), "fn needle() {}\n").unwrap();
    dir
}

/// A thread with one finished turn in the env's project.
async fn thread(env: &Env, server: &TestServer) -> ThreadId {
    server.reply(answer("Hi."));
    let handle = env.start("Hello").await;
    let thread = handle.thread();
    finish(handle).await;
    thread
}

/// Runs a turn in which the model makes the calls, `(id, tool, input)`, in one response.
async fn turn(env: &Env, server: &TestServer, thread: ThreadId, calls: &[(&str, &str, Value)]) {
    let blocks: String = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, input))| tool_use_block(index, id, name, input))
        .collect();
    server.reply(Reply::sse(
        message_start("msg_1", 10) + &blocks + &message_end("tool_use", 5),
    ));
    server.reply(answer("Done."));
    finish(started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Go"))
            .await
            .unwrap(),
    ))
    .await;
}

/// The result of the call with the id, from the thread's transcript.
async fn result(env: &Env, thread: ThreadId, id: &str) -> (String, bool) {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .iter()
        .flat_map(|record| &record.messages)
        .flat_map(|message| &message.content)
        .rev()
        .find_map(|block| match block {
            ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } if tool_use_id == id => Some((content.clone(), *is_error)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the call {id} has no result"))
}

/// The `<checkout-path>` notices of the last turn of the thread.
async fn notices_of_last_turn(env: &Env, thread: ThreadId) -> Vec<String> {
    let transcript = env.runtime.transcript(thread).await.unwrap();
    transcript
        .turns
        .last()
        .unwrap()
        .messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::Text { text } if text.starts_with("<checkout-path>") => {
                Some(text.clone())
            }
            _ => None,
        })
        .collect()
}

async fn prompt(env: &Env, server: &TestServer, thread: ThreadId) {
    server.reply(answer("Ok."));
    finish(started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Next"))
            .await
            .unwrap(),
    ))
    .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn the_tools_read_and_edit_an_attached_project_by_its_alias() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    fs::write(env.project().join("local.txt"), "local file\n").unwrap();
    let api = other_project(&env, "api");
    let mut events = env.runtime.subscribe();

    let attached = env
        .runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();

    assert_eq!(attached.len(), 1);
    assert_eq!(attached[0].alias, "api");
    assert_eq!(attached[0].root, api);
    assert_eq!(
        events.recv().await.unwrap(),
        InstanceEvent::AttachmentsChanged { thread }
    );
    turn(
        &env,
        &server,
        thread,
        &[
            ("read", "read_file", json!({ "path": "api/README.md" })),
            (
                "absolute",
                "read_file",
                json!({ "path": api.join("src/lib.rs") }),
            ),
            (
                "edit",
                "edit_file",
                json!({ "path": "api/src/lib.rs", "edits": [{ "old_string": "fn needle() {}", "new_string": "fn needle() { 1 }" }] }),
            ),
            ("list", "list_directory", json!({ "path": "api" })),
            ("local", "read_file", json!({ "path": "local.txt" })),
            ("escape", "read_file", json!({ "path": "api/../../outside.txt" })),
        ],
    )
    .await;

    let (read, failed) = result(&env, thread, "read").await;
    assert!(!failed && read.contains("api readme"), "{read}");
    let (absolute, failed) = result(&env, thread, "absolute").await;
    assert!(!failed && absolute.contains("fn needle"), "{absolute}");
    let (edit, failed) = result(&env, thread, "edit").await;
    assert!(!failed, "{edit}");
    assert_eq!(
        fs::read_to_string(api.join("src/lib.rs")).unwrap(),
        "fn needle() { 1 }\n"
    );
    let (list, failed) = result(&env, thread, "list").await;
    assert!(!failed && list.contains("README.md"), "{list}");
    let (local, failed) = result(&env, thread, "local").await;
    assert!(!failed && local.contains("local file"), "{local}");
    let (escape, failed) = result(&env, thread, "escape").await;
    assert!(failed, "{escape}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_checkout_path_notice_lists_the_attachments_only_when_they_change() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");

    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();
    prompt(&env, &server, thread).await;

    let notices = notices_of_last_turn(&env, thread).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(
        notices[0].contains(&format!("- `api` -> {}", api.display())),
        "{}",
        notices[0]
    );
    prompt(&env, &server, thread).await;
    assert_eq!(
        notices_of_last_turn(&env, thread).await,
        Vec::<String>::new()
    );

    assert!(env.runtime.detach_project(thread, "api").await.unwrap());
    prompt(&env, &server, thread).await;

    let notices = notices_of_last_turn(&env, thread).await;
    assert_eq!(notices.len(), 1, "{notices:?}");
    assert!(!notices[0].contains("`api`"), "{}", notices[0]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_round_updates_the_tools_and_the_notice_together() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");
    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    server.reply(
        Reply::sse(
            message_start("msg_1", 10)
                + &text_block(0, &["Checking"])
                + &tool_use_block(1, "first", "read_file", &json!({ "path": "api/README.md" })),
        )
        .then(Piece::Wait(Arc::clone(&release)))
        .then(Piece::Bytes(message_end("tool_use", 5).into_bytes())),
    );
    server.reply(Reply::sse(
        message_start("msg_2", 10)
            + &tool_use_block(
                0,
                "second",
                "read_file",
                &json!({ "path": "api/README.md" }),
            )
            + &message_end("tool_use", 5),
    ));
    server.reply(answer("Done."));
    let mut handle = started(
        env.runtime
            .prompt_thread(thread, Prompt::text("Check"))
            .await
            .unwrap(),
    );
    loop {
        let event = common::next(&mut handle).await.unwrap();
        if matches!(event, TurnEvent::ToolStarted { .. }) {
            break;
        }
    }
    assert!(env.runtime.detach_project(thread, "api").await.unwrap());
    release.notify_one();
    finish(handle).await;
    assert!(!result(&env, thread, "first").await.1);
    assert!(result(&env, thread, "second").await.1);
    let notices = notices_of_last_turn(&env, thread).await;
    assert_eq!(notices.len(), 2);
    assert!(notices[0].contains("`api` ->"));
    assert!(!notices[1].contains("`api` ->"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_virtual_attachment_reaches_its_real_members() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");
    let workspace = env
        .runtime
        .create_virtual_workspace("Services", &[("api".to_owned(), api.clone())])
        .await
        .unwrap();
    env.runtime
        .attach_project(thread, &workspace.opened.checkout.root, Some("services"))
        .await
        .unwrap();

    turn(
        &env,
        &server,
        thread,
        &[(
            "read",
            "read_file",
            json!({ "path": "services/api/README.md" }),
        )],
    )
    .await;

    let (read, failed) = result(&env, thread, "read").await;
    assert!(!failed && read.contains("api readme"), "{read}");
    assert!(
        notices_of_last_turn(&env, thread).await[0]
            .contains(&format!("`services/api` -> {}", api.display()))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn taking_a_project_out_drops_it_from_the_thread() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");
    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();

    assert!(env.runtime.detach_project(thread, "api").await.unwrap());

    assert_eq!(env.runtime.thread_attachments(thread).await.unwrap(), []);
    assert!(!env.runtime.detach_project(thread, "api").await.unwrap());
    turn(
        &env,
        &server,
        thread,
        &[("read", "read_file", json!({ "path": "api/README.md" }))],
    )
    .await;
    let (read, failed) = result(&env, thread, "read").await;
    assert!(failed, "{read}");
    assert!(!read.contains("api readme"), "{read}");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_alias_is_unique_in_the_thread_and_a_plain_folder_name() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let first = other_project(&env, "api");
    let second = fs::canonicalize(env.dir.path()).unwrap().join("more/api");
    fs::create_dir_all(&second).unwrap();

    env.runtime
        .attach_project(thread, &first, None)
        .await
        .unwrap();
    let attached = env
        .runtime
        .attach_project(thread, &second, None)
        .await
        .unwrap();

    let aliases: Vec<&str> = attached
        .iter()
        .map(|member| member.alias.as_str())
        .collect();
    assert_eq!(aliases, ["api", "api-2"]);
    let third = other_project(&env, "web");
    for alias in ["api", "../web", ".hidden", ""] {
        let refused = env
            .runtime
            .attach_project(thread, &third, Some(alias))
            .await;
        assert!(
            matches!(
                refused,
                Err(RuntimeError::Db(DbError::AttachmentAlias { .. }))
            ),
            "{alias}: {refused:?}"
        );
    }
    let again = env
        .runtime
        .attach_project(thread, &first, Some("again"))
        .await;
    assert!(
        matches!(
            again,
            Err(RuntimeError::Db(DbError::AlreadyAttached { .. }))
        ),
        "{again:?}"
    );
    let own = env
        .runtime
        .attach_project(thread, &env.project(), Some("own"))
        .await;
    assert!(
        matches!(own, Err(RuntimeError::Db(DbError::AlreadyAttached { .. }))),
        "{own:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fork_keeps_the_attachments_and_deleting_the_thread_takes_them_along() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");
    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();

    let fork = env.runtime.fork_thread(thread, None).await.unwrap();

    let inherited = env.runtime.thread_attachments(fork.id).await.unwrap();
    assert_eq!(inherited.len(), 1);
    assert_eq!(inherited[0].alias, "api");
    assert_eq!(inherited[0].root, api);
    turn(
        &env,
        &server,
        fork.id,
        &[("read", "read_file", json!({ "path": "api/README.md" }))],
    )
    .await;
    let (read, failed) = result(&env, fork.id, "read").await;
    assert!(!failed && read.contains("api readme"), "{read}");
    env.runtime.delete_thread(fork.id).await.unwrap();
    assert_eq!(
        env.runtime.thread_attachments(thread).await.unwrap().len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_picker_offers_the_other_projects_but_the_attached_ones() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    let thread = thread(&env, &server).await;
    let api = other_project(&env, "api");
    let web = other_project(&env, "web");
    env.runtime.open_workspace(&api).await.unwrap();
    env.runtime.open_workspace(&web).await.unwrap();

    let offered = env.runtime.attachable_projects(thread).await.unwrap();

    // Two projects opened in the same millisecond come in either order.
    let mut listed: Vec<(&str, &PathBuf)> = offered
        .iter()
        .map(|project| (project.name.as_str(), &project.root))
        .collect();
    listed.sort();
    assert_eq!(listed, [("api", &api), ("web", &web)]);
    env.runtime
        .attach_project(thread, &api, None)
        .await
        .unwrap();
    let offered = env.runtime.attachable_projects(thread).await.unwrap();
    let roots: Vec<&PathBuf> = offered.iter().map(|project| &project.root).collect();
    assert_eq!(roots, [&web]);
}
