//! What the open transcript shows around its messages (#137): how long each command ran on its
//! card, the rail of the person's messages at the right edge, and ⌘-click (Ctrl-click off macOS)
//! on a relative link, which opens the checkout's file.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, MouseButton, VisualTestContext, point, px};
use serde_json::json;
use trama_app::ThreadView;
use trama_app::transcript::duration_label;
use trama_core::{ContentBlock, ModelRef, Role, StopReason, ThreadId, TurnId, TurnState};

use crate::common::anthropic::{message_end, message_start};
use crate::common::{
    Env, Reply, answer, bounds, character, document, held, open_thread, shows, tool_use_block,
    until,
};

pub fn text(text: &str) -> Vec<ContentBlock> {
    vec![ContentBlock::Text {
        text: text.to_owned(),
    }]
}

pub fn database(env: &Env) -> trama_db::Db {
    trama_db::Db::open(
        &env.runtime().instance().database(),
        trama_core::SystemClock,
    )
    .unwrap()
}

/// Records a finished turn of the thread straight in the database, as another process would.
pub fn record_turn(
    db: &mut trama_db::Db,
    thread: ThreadId,
    prompt: &str,
    reply: Vec<(Role, Vec<ContentBlock>)>,
) -> TurnId {
    let version = db.thread(thread).unwrap().mutation_version;
    let model = ModelRef::new("anthropic", "claude-opus-5-5");
    let (turn, _) = db
        .submit_prompt(thread, text(prompt), model, version)
        .unwrap()
        .turn()
        .unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
    db.advance_turn(turn.id, TurnState::Streaming, None, version)
        .unwrap();
    for (role, content) in reply {
        let version = db.thread(thread).unwrap().mutation_version;
        db.append_message(turn.id, role, content, version).unwrap();
    }
    let version = db.thread(thread).unwrap().mutation_version;
    let state = TurnState::Completed {
        stop: StopReason::EndTurn,
    };
    db.close_turn(turn.id, None, state, None, version).unwrap();
    turn.id
}

#[test]
fn the_time_of_a_command_reads_as_the_reference_writes_it() {
    for (millis, label) in [
        (0, "0ms"),
        (18, "18ms"),
        (999, "999ms"),
        (1_000, "1s"),
        (59_999, "59s"),
        (60_000, "1m"),
        (125_000, "2m 5s"),
        (3_600_000, "1h"),
        (3_780_000, "1h 3m"),
        (86_400_000, "1d"),
        (187_200_000, "2d 4h"),
    ] {
        assert_eq!(duration_label(millis), label, "{millis}ms");
    }
}

#[gpui::test]
fn a_command_card_shows_how_long_its_command_ran(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let mut db = database(&env);
    let thread = db
        .create_thread(env.workspace_checkout(), Some("Phases"))
        .unwrap()
        .id;
    let command = |id: &str| ContentBlock::ToolUse {
        id: id.to_owned(),
        name: "terminal".to_owned(),
        input: json!({ "command": "ls .planning/phases/" }),
    };
    let output = |id: &str| ContentBlock::ToolResult {
        tool_use_id: id.to_owned(),
        content: "27-brand-assets-ingestion".to_owned(),
        is_error: false,
    };
    let turn = record_turn(
        &mut db,
        thread,
        "List the phases",
        vec![
            (Role::Assistant, vec![command("timed"), command("untimed")]),
            (Role::User, vec![output("timed"), output("untimed")]),
        ],
    );
    db.record_tool_duration(turn, "timed", 18).unwrap();
    drop(db);
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "action-timed".to_owned()));
    assert!(shows(cx, "terminal-execution-timing-18ms".to_owned()));
    assert!(shows(cx, "action-untimed".to_owned()));
    let timed = bounds(cx, "action-timed".to_owned());
    let label = bounds(cx, "terminal-execution-timing-18ms".to_owned());
    assert!(
        timed.contains(&label.center()),
        "the time sits on its own card"
    );
}

#[gpui::test]
fn a_completed_command_shows_its_duration_while_the_turn_is_running(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = database(&env)
        .create_thread(env.workspace_checkout(), Some("Command"))
        .unwrap()
        .id;
    env.server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &tool_use_block(0, "timed", "terminal", &json!({ "command": "echo ready" }))
            + &message_end("tool_use", 5),
    ));
    let (reply, release) = held("Done.");
    env.server.reply(reply);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("Run a command");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    until(cx, |cx| {
        let millis = view.read_with(cx, |view, cx| {
            view.store()
                .read(cx)
                .turns()
                .into_iter()
                .flatten()
                .find_map(|piece| {
                    if let trama_app::transcript::Piece::Output {
                        id, duration_ms, ..
                    } = piece
                        && id == "timed"
                    {
                        return duration_ms;
                    }
                    None
                })
        });
        millis.is_some_and(|ms| {
            shows(
                cx,
                format!("terminal-execution-timing-{}", duration_label(ms)),
            )
        })
    });
    assert!(view.read_with(cx, |view, cx| view.store().read(cx).is_running()));
    release.notify_one();
    until(cx, |cx| {
        !view.read_with(cx, |view, cx| view.store().read(cx).is_running())
    });
}

/// A thread of questions, each with an answer long enough to scroll the view.
pub fn long_thread(env: &Env, prompts: impl IntoIterator<Item = impl AsRef<str>>) -> ThreadId {
    let mut db = database(env);
    let thread = db
        .create_thread(env.workspace_checkout(), Some("Questions"))
        .unwrap()
        .id;
    let long = (1..=40)
        .map(|line| format!("Line {line} of the answer."))
        .collect::<Vec<_>>()
        .join("\n\n");
    for prompt in prompts {
        record_turn(
            &mut db,
            thread,
            prompt.as_ref(),
            vec![(Role::Assistant, text(&long))],
        );
    }
    thread
}

fn top_row(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> f64 {
    view.update_in(cx, |view, _, cx| {
        view.editor()
            .update(cx, |editor, cx| editor.scroll_position(cx).y)
    })
}

#[gpui::test]
fn the_rail_marks_each_message_of_the_person_and_jumps_to_the_one_clicked(
    cx: &mut gpui::TestAppContext,
) {
    let env = Env::new();
    let thread = long_thread(
        &env,
        ["First question", "Second question", "Third question"],
    );
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "rail-marker-2-current".to_owned()));
    assert!(shows(cx, "rail-marker-0".to_owned()));
    assert!(shows(cx, "rail-marker-1".to_owned()));
    let rail = bounds(cx, "user-message-rail".to_owned());
    let transcript = bounds(cx, "transcript-editor".to_owned());
    assert!(
        rail.left() > transcript.right(),
        "the rail sits right of the text column"
    );

    let first = bounds(cx, "rail-marker-0".to_owned()).center();
    cx.simulate_click(first, Modifiers::none());

    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));
    assert!(top_row(&view, cx) < 1.0, "the first message is at the top");
    let second = bounds(cx, "rail-marker-1".to_owned()).center();
    cx.simulate_click(second, Modifiers::none());
    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));
}

#[gpui::test]
fn the_rail_can_reach_earlier_and_later_messages(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = long_thread(&env, (1..=26).map(|index| format!("Question {index}")));
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "rail-marker-25-current".to_owned()));
    let earlier = bounds(cx, "rail-Earlier".to_owned()).center();
    cx.simulate_click(earlier, Modifiers::none());

    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));
    let later = bounds(cx, "rail-Later".to_owned()).center();
    cx.simulate_click(later, Modifiers::none());
    until(cx, |cx| shows(cx, "rail-marker-24-current".to_owned()));
}

#[gpui::test]
fn a_thread_without_messages_of_the_person_shows_no_rail(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);

    assert!(!shows(cx, "user-message-rail".to_owned()));
}

/// Where the text sits on the screen, on its second character.
fn screen_point(
    view: &Entity<ThreadView>,
    text: &str,
    cx: &mut VisualTestContext,
) -> gpui::Point<gpui::Pixels> {
    let start = document(view, cx).find(text).unwrap() + 2;
    let at = character(view, start, cx);
    at.origin + point(px(2.), at.size.height / 2.)
}

#[gpui::test]
fn command_clicking_a_relative_link_opens_the_file_of_the_checkout(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let notes = env.project().join("notes.md");
    std::fs::write(&notes, "notes").unwrap();
    env.server
        .reply(answer("See [the notes](notes.md) for the details."));
    let thread = env.answered("Where are the notes?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    // A relative link resolves against the checkout, which the store reads after the transcript.
    until(cx, |cx| {
        document(&view, cx).contains("[the notes]")
            && view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });
    let link = screen_point(&view, "[the notes]", cx);

    cx.simulate_click(link, Modifiers::none());
    cx.run_until_parked();
    let caret = view.read_with(cx, ThreadView::selected_range).start;
    let label = document(&view, cx).find("[the notes]").unwrap() + 1;
    assert!(
        (label..label + "the notes".len()).contains(&caret),
        "the click lands on the link"
    );
    assert_eq!(
        opened(&window, cx),
        None,
        "a plain click only moves the caret"
    );

    let other = screen_point(&view, "for the details.", cx);
    let secondary = cx.update(|_, cx| Modifiers::secondary_key(cx));
    cx.simulate_mouse_down(other, MouseButton::Left, secondary);
    cx.simulate_mouse_move(link, MouseButton::Left, secondary);
    cx.simulate_mouse_up(link, MouseButton::Left, secondary);
    cx.run_until_parked();
    assert_eq!(
        opened(&window, cx),
        None,
        "a drag ending on a link selects text"
    );

    cx.simulate_click(other, Modifiers::none());
    cx.simulate_click(link, secondary);

    until(cx, |cx| opened(&window, cx).is_some());
    assert!(cx.opened_url().is_none(), "the file opens in a tab (#200)");
    assert_eq!(
        opened(&window, cx).unwrap().canonicalize().unwrap(),
        notes.canonicalize().unwrap()
    );

    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-k"
    } else {
        "ctrl-k"
    });
    until(cx, |cx| {
        shows(cx, "command-palette-file-notes.md".to_owned())
    });
}

/// The file of the file pane's active tab (#200), where a link to a file opens.
fn opened(
    window: &gpui::Entity<trama_app::TramaWindow>,
    cx: &VisualTestContext,
) -> Option<std::path::PathBuf> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane()?.read(cx);
        let tab = pane.active_tab()?.read(cx);
        Some(tab.file().root()?.join(&tab.file().path))
    })
}
