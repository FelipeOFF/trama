//! The card of the rail of messages (#171), as the reference's `UserMessageRail`: hovering a dash
//! shows the prompt, the summary of its turn, who sent it, the model and when; ⌘-click (Ctrl-click
//! off macOS) bookmarks the message, and ⌥-scroll (Alt-scroll) jumps from message to message.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Modifiers, ScrollDelta, ScrollEvent, VisualTestContext, point, px};
use trama_app::time_label::sent_label;
use trama_core::{Role, Timestamp};

use crate::common::anthropic::{message_end, message_start, text_block};
use crate::common::{Env, PERSON, Piece, Reply, bounds, open_thread, shows, until};
use crate::transcript_details::{database, long_thread, record_turn, text};

/// The modifier of a bookmark click: ⌘ on macOS, Ctrl elsewhere.
fn bookmark_key() -> Modifiers {
    if cfg!(target_os = "macos") {
        Modifiers::command()
    } else {
        Modifiers::control()
    }
}

fn hint(action: &str) -> String {
    let key = if cfg!(target_os = "macos") {
        "⌘"
    } else {
        "Ctrl"
    };
    format!("rail-card-hint-{key} + click to {action}")
}

fn hover(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_mouse_move(at, None, Modifiers::none());
}

#[gpui::test]
fn hovering_a_dash_shows_the_card_of_its_message(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let mut db = database(&env);
    let thread = db
        .create_thread(env.workspace_checkout(), Some("Repo"))
        .unwrap()
        .id;
    let turn = record_turn(
        &mut db,
        thread,
        "Analise esse repo para mim",
        vec![(Role::Assistant, text("It is a Rust workspace."))],
    );
    db.save_turn_summary(
        thread,
        turn,
        "The user asked for an analysis of the repository, and the agent described it.",
    )
    .unwrap();
    drop(db);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));
    assert!(!shows(cx, "rail-card".to_owned()));

    hover(cx, "rail-marker-0-current");

    until(cx, |cx| shows(cx, "rail-card".to_owned()));
    let card = bounds(cx, "rail-card".to_owned());
    let rail = bounds(cx, "user-message-rail".to_owned());
    assert!(
        card.right() <= rail.left(),
        "the card opens left of the rail"
    );
    for selector in [
        "rail-card-prompt-Analise esse repo para mim".to_owned(),
        "rail-card-summary-The user asked for an analysis of the repository, and the agent \
         described it."
            .to_owned(),
        format!("rail-card-sender-{PERSON}"),
        "rail-card-avatar-FO".to_owned(),
        "rail-card-model-claude-opus-5-5-via-Anthropic".to_owned(),
        "rail-card-time".to_owned(),
        hint("bookmark"),
        "rail-card-scroll-hint".to_owned(),
    ] {
        assert!(shows(cx, selector.clone()), "the card shows {selector}");
    }
}

#[gpui::test]
fn the_card_leaves_out_the_summary_until_the_turn_has_one(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let reply =
        |text| message_start("msg", 12) + &text_block(0, &[text]) + &message_end("end_turn", 3);
    env.server.reply(Reply::sse(reply("First answer")));
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    let summary = "The user asked a question, and the agent answered.";
    env.server.summary_reply(
        Reply::sse("")
            .then(Piece::Wait(release.clone()))
            .then(Piece::Bytes(reply(summary).into_bytes())),
    );
    let thread = env.answered("First question");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));

    hover(cx, "rail-marker-0-current");

    until(cx, |cx| shows(cx, "rail-card".to_owned()));
    assert!(shows(cx, "rail-card-prompt-First question".to_owned()));
    assert!(!shows(cx, "rail-card-summary".to_owned()));

    release.notify_one();
    until(cx, |cx| shows(cx, format!("rail-card-summary-{summary}")));
}

#[gpui::test]
fn the_card_updates_after_another_process_saves_a_summary(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = long_thread(&env, ["First question"]);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));
    hover(cx, "rail-marker-0-current");
    until(cx, |cx| shows(cx, "rail-card".to_owned()));
    assert!(!shows(cx, "rail-card-summary".to_owned()));

    let mut db = database(&env);
    let turn = db.load_transcript(thread).unwrap().turns[0].turn.id;
    let summary = "The agent answered the first question.";
    assert!(db.save_turn_summary(thread, turn, summary).unwrap());

    until(cx, |cx| {
        cx.executor()
            .advance_clock(trama_app::sidebar::REREAD_INTERVAL);
        shows(cx, format!("rail-card-summary-{summary}"))
    });
}

#[gpui::test]
fn a_bookmark_click_marks_the_message_and_another_removes_the_mark(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = long_thread(&env, ["First question", "Second question"]);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));

    let first = bounds(cx, "rail-marker-0".to_owned()).center();
    cx.simulate_click(first, bookmark_key());

    until(cx, |cx| shows(cx, "rail-marker-0-bookmarked".to_owned()));
    assert!(
        shows(cx, "rail-marker-1-current".to_owned()),
        "a bookmark click does not scroll"
    );
    let transcript = database(&env).load_transcript(thread).unwrap();
    assert_eq!(transcript.turns[0].bookmarks.len(), 1);
    hover(cx, "rail-marker-0-bookmarked");
    until(cx, |cx| shows(cx, hint("remove")));

    let first = bounds(cx, "rail-marker-0-bookmarked".to_owned()).center();
    cx.simulate_click(first, bookmark_key());

    until(cx, |cx| shows(cx, "rail-marker-0".to_owned()));
    assert!(
        database(&env).load_transcript(thread).unwrap().turns[0]
            .bookmarks
            .is_empty()
    );
}

#[gpui::test]
fn a_bookmark_stays_when_the_thread_opens_again(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = long_thread(&env, ["First question"]);
    let message = database(&env).load_transcript(thread).unwrap().turns[0]
        .messages
        .iter()
        .find(|message| message.role == Role::User)
        .unwrap()
        .id;
    database(&env)
        .toggle_message_bookmark(thread, message)
        .unwrap();
    let (window, cx) = env.open(cx);

    open_thread(&window, thread, cx);

    until(cx, |cx| {
        shows(cx, "rail-marker-0-current-bookmarked".to_owned())
    });
}

#[gpui::test]
fn a_message_with_multiple_blocks_has_one_marker(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let mut db = database(&env);
    let thread = db
        .create_thread(env.workspace_checkout(), Some("Queued message"))
        .unwrap()
        .id;
    let mut queued = text("First block");
    queued.extend(text("Second block"));
    record_turn(
        &mut db,
        thread,
        "First question",
        vec![
            (Role::Assistant, text("First answer")),
            (Role::User, queued),
            (Role::Assistant, text("Second answer")),
        ],
    );
    drop(db);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "user-message-rail".to_owned()));
    assert!(shows(cx, "rail-marker-0".to_owned()));
    assert!(shows(cx, "rail-marker-1-current".to_owned()));
    assert!(!shows(cx, "rail-marker-2-current".to_owned()));
}

fn alt_scroll(cx: &mut VisualTestContext, delta: ScrollDelta) {
    let position = bounds(cx, "transcript-editor".to_owned()).center();
    cx.simulate_event(ScrollEvent {
        position,
        delta,
        modifiers: Modifiers::alt(),
        ..ScrollEvent::default()
    });
}

#[gpui::test]
fn alt_scroll_jumps_from_message_to_message(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let thread = long_thread(&env, ["First", "Second", "Third"]);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-2-current".to_owned()));

    alt_scroll(cx, ScrollDelta::Lines(point(0., 1.)));
    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));
    alt_scroll(cx, ScrollDelta::Lines(point(0., 1.)));
    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));
    // A trackpad's scroll jumps once its pixels make a line.
    alt_scroll(cx, ScrollDelta::Pixels(point(px(0.), px(-12.))));
    alt_scroll(cx, ScrollDelta::Pixels(point(px(0.), px(-12.))));

    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));
}

#[gpui::test]
fn alt_scroll_moves_one_marker_at_a_time_when_the_end_is_visible(cx: &mut gpui::TestAppContext) {
    let env = Env::new();
    let mut db = database(&env);
    let thread = db
        .create_thread(env.workspace_checkout(), Some("Short thread"))
        .unwrap()
        .id;
    for prompt in ["First", "Second", "Third"] {
        record_turn(
            &mut db,
            thread,
            prompt,
            vec![(Role::Assistant, text("Done."))],
        );
    }
    drop(db);
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    until(cx, |cx| shows(cx, "rail-marker-2-current".to_owned()));

    let position = bounds(cx, "rail-marker-2-current".to_owned()).center();
    cx.simulate_event(ScrollEvent {
        position,
        delta: ScrollDelta::Lines(point(0., 1.)),
        modifiers: Modifiers::alt(),
        ..ScrollEvent::default()
    });
    until(cx, |cx| shows(cx, "rail-marker-1-current".to_owned()));
    alt_scroll(cx, ScrollDelta::Lines(point(0., 1.)));
    until(cx, |cx| shows(cx, "rail-marker-0-current".to_owned()));
}

#[test]
fn the_time_of_a_message_reads_relative_then_absolute() {
    let zone = jiff::tz::TimeZone::UTC;
    let now = jiff::civil::date(2026, 11, 28)
        .at(12, 38, 0, 0)
        .to_zoned(zone)
        .unwrap();
    let at = |month, day, hour, minute| {
        let at = jiff::civil::date(2026, month, day)
            .at(hour, minute, 0, 0)
            .to_zoned(jiff::tz::TimeZone::UTC)
            .unwrap();
        Timestamp::from_millis(at.timestamp().as_millisecond())
    };
    for (sent, label) in [
        (at(11, 28, 12, 38), "just now (today at 12:38 PM)"),
        (at(11, 28, 12, 37), "1 minute ago (today at 12:37 PM)"),
        (at(11, 28, 12, 30), "8 minutes ago (today at 12:30 PM)"),
        (at(11, 28, 9, 5), "3 hours ago (today at 9:05 AM)"),
        (at(11, 27, 23, 0), "13 hours ago (yesterday at 11:00 PM)"),
        (at(11, 26, 0, 15), "2 days ago (Nov 26 at 12:15 AM)"),
        (at(11, 7, 8, 0), "3 weeks ago (Nov 7 at 8:00 AM)"),
        (at(2, 3, 8, 0), "9 months ago (Feb 3 at 8:00 AM)"),
    ] {
        assert_eq!(sent_label(sent, &now), label);
    }
    let last_year = jiff::civil::date(2025, 3, 1)
        .at(8, 0, 0, 0)
        .to_zoned(jiff::tz::TimeZone::UTC)
        .unwrap();
    assert_eq!(
        sent_label(
            Timestamp::from_millis(last_year.timestamp().as_millisecond()),
            &now
        ),
        "1 year ago (Mar 1, 2025 at 8:00 AM)"
    );
}
