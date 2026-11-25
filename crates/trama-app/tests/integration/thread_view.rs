//! The open thread in the GPUI test context, with the runtime inside the app over the fake
//! provider: the recorded transcript, sending from the composer, the live reply, the send keys,
//! Stop and ⎋, the queue and Send Now.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use serde_json::json;
use tokio::sync::Notify;
use trama_app::{ThreadView, TramaWindow};
use trama_core::{ThreadId, TurnState};

use crate::common::{
    Env, Piece, Reply, answer, anthropic, bounds, hanging, shows, thinking_block, tool_use_block,
    until,
};

/// Opens the thread from the sidebar and waits for its transcript.
fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() == thread && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

fn draft(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::draft_text)
}

/// Whether the fake provider got a turn request whose last message has the text.
fn asked(env: &Env, text: &str) -> bool {
    env.server.requests().iter().any(|request| {
        request.path.starts_with("/v1/messages")
            && request.json()["messages"]
                .as_array()
                .and_then(|messages| messages.last())
                .is_some_and(|message| message.to_string().contains(text))
    })
}

/// A reply that streams `first`, waits for the test to release it, and then ends with `rest`.
fn streamed(first: &str, rest: &str) -> (Reply, Arc<Notify>) {
    let release = Arc::new(Notify::new());
    let reply = Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &anthropic::block_start(0, json!({ "type": "text", "text": "" }))
            + &anthropic::delta(0, json!({ "type": "text_delta", "text": first })),
    )
    .then(Piece::Wait(Arc::clone(&release)))
    .then(Piece::Bytes(
        (anthropic::delta(0, json!({ "type": "text_delta", "text": rest }))
            + &anthropic::block_stop(0)
            + &anthropic::message_end("end_turn", 9))
            .into_bytes(),
    ));
    (reply, release)
}

#[gpui::test]
fn opening_a_thread_shows_its_transcript_with_markdown_and_the_actions_grouped(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    std::fs::write(env.project().join("notes.md"), "# Notes\n").unwrap();
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &anthropic::text_block(0, &["Let me look."])
            + &thinking_block(1, "Two tools will do.")
            + &tool_use_block(2, "toolu_1", "list_directory", &json!({ "path": "." }))
            + &tool_use_block(3, "toolu_2", "read_file", &json!({ "path": "notes.md" }))
            + &anthropic::message_end("tool_use", 5),
    ));
    env.server.reply(answer(
        "## Result\n\nThe project has **one** file, see [the notes](notes.md):\n\n```rust\nfn main() {}\n```\n\n| File | Lines |\n|---|---|\n| notes.md | 1 |",
    ));
    let thread = env.answered("Check the project");
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    let text = document(&view, cx);
    assert!(
        text.starts_with("Check the project\n\nLet me look.\n\n"),
        "{text}"
    );
    assert!(
        text.contains("Listed a directory, read a file, thought"),
        "{text}"
    );
    assert!(!text.contains("<checkout-path>"), "{text}");
    assert!(shows(cx, "fold-0:0".to_owned()));
    assert!(!shows(cx, "action-toolu_1".to_owned()));
    assert!(shows(cx, "heading".to_owned()));
    assert!(shows(cx, "code-block".to_owned()));
    assert!(shows(cx, "table".to_owned()));

    let fold = bounds(cx, "fold-0:0".to_owned()).center();
    cx.simulate_click(fold, Modifiers::none());
    until(cx, |cx| shows(cx, "action-toolu_2".to_owned()));
    assert!(shows(cx, "action-toolu_1".to_owned()));
    assert!(document(&view, cx).contains("Two tools will do."));
}

#[gpui::test]
fn the_bar_shows_the_checkout_and_branch_of_the_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    let git = std::process::Command::new("git")
        .args(["init", "-q", "-b", "main"])
        .current_dir(env.project())
        .status()
        .unwrap();
    assert!(git.success());
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "bar-project-project".to_owned()));
    assert!(shows(cx, "bar-branch-main".to_owned()));
    assert!(shows(cx, "bar-checkout".to_owned()));
    assert!(shows(cx, "bar-add-project".to_owned()));
    assert!(shows(cx, "send-button-disabled".to_owned()));
    cx.simulate_input("Next");
    assert!(shows(cx, "send-button-enabled".to_owned()));
}

#[gpui::test]
fn the_bar_of_a_thread_without_a_project_shows_no_checkout_and_its_turn_runs(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Hello from nowhere."));
    let thread = env.without_project();
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });

    assert!(!shows(cx, "bar-checkout".to_owned()));
    assert!(shows(cx, "bar-add-project".to_owned()));
    let place = view.read_with(cx, |view, cx| {
        view.store().read(cx).place().cloned().unwrap()
    });
    assert_eq!(place.project, None);
    assert_eq!(place.branch, None);

    cx.simulate_input("Hi");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Hello from nowhere.")
    });
    assert!(document(&view, cx).contains("Hi"));
}

#[gpui::test]
fn cmd_enter_sends_the_draft_and_the_reply_arrives_live_while_enter_breaks_the_line(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    let (reply, release) = streamed("Live ", "answer.");
    env.server.reply(reply);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("Second, line one");
    cx.simulate_keystrokes("enter");
    cx.simulate_input("line two");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("line three");
    assert_eq!(draft(&view, cx), "Second, line one\nline two\nline three");
    assert!(!asked(&env, "line two"));

    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    // The stream's redaction holds the last characters back until more text comes.
    until(cx, |cx| document(&view, cx).contains("Live"));
    assert_eq!(draft(&view, cx), "");
    assert!(running(&view, cx));
    assert!(shows(cx, "stop-button".to_owned()));
    assert!(document(&view, cx).contains("Second, line one\nline two\nline three"));
    assert!(asked(&env, "line three"));

    release.notify_one();
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Live answer.")
    });
}

#[gpui::test]
fn with_send_message_with_modifier_off_enter_sends(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(
        env.settings_file(),
        r#"{ "send_message_with_modifier": false }"#,
    )
    .unwrap();
    env.server.reply(answer("Second answer."));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    assert!(!view.read_with(cx, |view, _| view.sends_with_modifier()));

    cx.simulate_input("Second");
    cx.simulate_keystrokes("shift-enter");
    cx.simulate_input("more");
    assert_eq!(draft(&view, cx), "Second\nmore");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| document(&view, cx).ends_with("Second answer."));
    assert_eq!(draft(&view, cx), "");
    assert!(asked(&env, "more"));
}

#[gpui::test]
fn the_send_menu_switches_the_send_keys_and_keeps_the_choice(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(answer("Second answer."));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    assert!(view.read_with(cx, |view, _| view.sends_with_modifier()));

    let send = bounds(cx, "send-button-disabled".to_owned()).center();
    cx.simulate_mouse_down(send, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(send, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "send-shortcut-menu".to_owned()));
    let enter = bounds(cx, "send-with-enter".to_owned()).center();
    cx.simulate_click(enter, Modifiers::none());
    cx.run_until_parked();

    assert!(!view.read_with(cx, |view, _| view.sends_with_modifier()));
    assert!(!shows(cx, "send-shortcut-menu".to_owned()));
    assert!(!trama_app::composer_settings::send_with_modifier(
        &env.settings_file()
    ));
    let file: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(file["send_message_with_modifier"], false);

    cx.simulate_input("Second");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| document(&view, cx).ends_with("Second answer."));
}

/// The state of the thread's last turn.
fn last_state(env: &Env, thread: ThreadId) -> TurnState {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            let transcript = runtime.transcript(thread).await.unwrap();
            transcript.turns.last().unwrap().turn.state.clone()
        }))
        .unwrap()
}

#[gpui::test]
fn stop_and_escape_cancel_the_turn(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(hanging("Working on it"));
    env.server.reply(hanging("Still working"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("Second");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).contains("Working on"));
    let stop = bounds(cx, "stop-button".to_owned()).center();
    cx.simulate_click(stop, Modifiers::none());
    until(cx, |cx| !running(&view, cx));
    assert_eq!(last_state(&env, thread), TurnState::Cancelled);
    assert!(shows(cx, "send-button-disabled".to_owned()));

    cx.simulate_input("Third");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).contains("Still work"));
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !running(&view, cx));
    assert_eq!(last_state(&env, thread), TurnState::Cancelled);
}

#[gpui::test]
fn returning_to_a_running_thread_keeps_its_live_reply_and_stop(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let first = env.answered("First");
    env.server.reply(answer("Second answer."));
    let second = env.answered("Second");
    env.server
        .reply(hanging("Still streaming the first thread"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, first, cx);

    cx.simulate_input("Continue the first thread");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| document(&view, cx).contains("Still streaming"));
    drop(view);

    drop(open_thread(&window, second, cx));
    let reopened = open_thread(&window, first, cx);
    assert!(running(&reopened, cx));
    assert!(document(&reopened, cx).contains("Still streaming"));
    assert!(shows(cx, "stop-button".to_owned()));

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !running(&reopened, cx));
    assert_eq!(last_state(&env, first), TurnState::Cancelled);
    assert_eq!(
        document(&reopened, cx).matches("Still streaming").count(),
        1
    );
}

#[gpui::test]
fn a_message_sent_during_a_turn_waits_in_the_queue_and_send_now_interrupts_the_turn(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(hanging("Working on it"));
    env.server.reply(answer("Both read."));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let send = trama_app::composer_settings::send_keys();

    cx.simulate_input("Second");
    cx.simulate_keystrokes(send);
    until(cx, |cx| document(&view, cx).contains("Working on"));
    cx.simulate_input("Third");
    cx.simulate_keystrokes(send);

    until(cx, |cx| shows(cx, "queued-0".to_owned()));
    assert_eq!(
        view.read_with(cx, |view, cx| view.store().read(cx).queue()),
        ["Third"]
    );
    assert!(running(&view, cx));
    assert!(!asked(&env, "Third"));

    cx.simulate_input("Fourth");
    let now = bounds(cx, "send-now".to_owned()).center();
    cx.simulate_click(now, Modifiers::none());

    until(cx, |cx| document(&view, cx).ends_with("Both read."));
    until(cx, |cx| !running(&view, cx));
    assert!(!shows(cx, "queued-0".to_owned()));
    assert!(asked(&env, "Fourth"));
    let text = document(&view, cx);
    assert_eq!(text.matches("Third").count(), 1, "{text}");
    assert_eq!(text.matches("Fourth").count(), 1, "{text}");
}

/// Records a thread straight in the database, as another process would: a question, thinking
/// alone, a failed command and a last command with its output.
fn recorded_thread(env: &Env) -> ThreadId {
    use trama_core::{ContentBlock, ModelRef, Reasoning, Role, StopReason};
    let checkout = env.workspace_checkout();
    let mut db = trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap();
    let thread = db.create_thread(checkout, Some("Recorded")).unwrap().id;
    let version = db.thread(thread).unwrap().mutation_version;
    let prompt = vec![ContentBlock::Text {
        text: "How are we?".to_owned(),
    }];
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let (turn, _) = db
        .submit_prompt(thread, prompt, model, version)
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    let command = |id: &str, command: &str| ContentBlock::ToolUse {
        id: id.to_owned(),
        name: "terminal".to_owned(),
        input: json!({ "command": command }),
    };
    let output = |id: &str, content: &str, is_error: bool| ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: content.to_owned(),
        is_error,
    };
    for (role, content) in [
        (
            Role::Assistant,
            vec![
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: "Check first".to_owned(),
                }),
                ContentBlock::Text {
                    text: "Checking.".to_owned(),
                },
                command("t1", "false"),
            ],
        ),
        (Role::User, vec![output("t1", "exit 1", true)]),
        (
            Role::Assistant,
            vec![
                ContentBlock::Text {
                    text: "Again.".to_owned(),
                },
                command("t2", "ls"),
            ],
        ),
        (Role::User, vec![output("t2", "a\nb\nc", false)]),
    ] {
        let version = db.thread(thread).unwrap().mutation_version;
        db.append_message(turn.id, role, content, version).unwrap();
    }
    let version = db.thread(thread).unwrap().mutation_version;
    let state = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    db.close_turn(turn.id, None, state, None, version).unwrap();
    thread
}

#[gpui::test]
fn a_group_that_ends_the_thread_shows_its_commands_open_and_thinking_alone_folds(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let thread = recorded_thread(&env);
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    assert!(shows(cx, "fold-0:0".to_owned()));
    assert!(shows(cx, "action-t2".to_owned()));
    assert!(!document(&view, cx).contains("Check first"));
    let thinking = bounds(cx, "fold-0:0".to_owned()).center();
    cx.simulate_click(thinking, Modifiers::none());
    until(cx, |cx| document(&view, cx).contains("Check first"));
    let group = bounds(cx, "fold-0:1".to_owned()).center();
    cx.simulate_click(group, Modifiers::none());
    until(cx, |cx| shows(cx, "action-t1".to_owned()));

    let last = bounds(cx, "fold-0:2".to_owned()).center();
    cx.simulate_click(last, Modifiers::none());
    until(cx, |cx| !shows(cx, "action-t2".to_owned()));
}

#[gpui::test]
fn a_pasted_image_in_the_draft_shows_and_folds_under_its_label(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    view.update_in(cx, |view, window, cx| {
        view.add_image(
            "shot",
            Arc::new(gpui::Image::from_bytes(
                gpui::ImageFormat::Png,
                include_bytes!("../../assets/pasted-screenshot.png").to_vec(),
            )),
        );
        view.set_draft("Look:\n![image](shot)\nabove", window, cx);
    });
    cx.run_until_parked();
    assert!(shows(cx, "pasted-image".to_owned()));

    let toggle = bounds(cx, "image-toggle".to_owned()).center();
    cx.simulate_click(toggle, Modifiers::none());
    cx.run_until_parked();

    assert!(view.read_with(cx, |view, _| view.image_folded("shot")));
    assert!(!shows(cx, "pasted-image".to_owned()));
}

#[gpui::test]
fn a_thread_that_refuses_the_message_says_why(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the build");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    // A forced reference to an environment that does not exist refuses the prompt, and the
    // thread stays in the sidebar, so its view stays open.
    cx.simulate_input("Again on @env:nowhere");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    until(cx, |cx| shows(cx, "thread-error".to_owned()));
    assert!(view.read_with(cx, |view, cx| view.store().read(cx).error().is_some()));
    assert_eq!(draft(&view, cx), "Again on @env:nowhere");
    assert!(!running(&view, cx));
}

#[gpui::test]
fn the_live_turn_shows_its_thinking_and_tools_as_they_start(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("First answer."));
    let thread = env.answered("First");
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &thinking_block(0, "List it")
            + &tool_use_block(1, "toolu_9", "list_directory", &json!({ "path": "." }))
            + &anthropic::message_end("tool_use", 5),
    ));
    let (reply, release_answer) = streamed("Listed", " it.");
    env.server.reply(reply);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("List the project");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    until(cx, |cx| {
        document(&view, cx).contains("Listed a directory, thought")
    });
    assert!(running(&view, cx));
    release_answer.notify_one();
    until(cx, |cx| {
        !running(&view, cx) && document(&view, cx).ends_with("Listed it.")
    });
}
