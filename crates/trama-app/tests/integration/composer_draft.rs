//! The draft at the end of the transcript (#166), in the GPUI test context: a new thread holds
//! only the draft, the person's avatar sits beside the first line of the draft and of her sent
//! messages, and ⌘A selects as the reference's `thread_select_all_target` does.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ops::Range;

use gpui::{Bounds, Entity, Pixels, TestAppContext, VisualTestContext};
use trama_app::ThreadView;

use crate::common::{Env, answer, bounds, character, held, open_thread, shows, until};

fn editor_bounds(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Bounds<Pixels> {
    let editor = view.read_with(cx, |view, _| view.editor().clone());
    editor.read_with(cx, |editor, _| {
        *editor.last_bounds().expect("the editor was drawn")
    })
}

fn transcript(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, ThreadView::transcript_text)
}

fn selection(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Range<usize> {
    view.read_with(cx, ThreadView::selected_range)
}

/// The avatar sits left of the line that starts at the offset, centered on it.
fn assert_beside(avatar: Bounds<Pixels>, line: Bounds<Pixels>) {
    let off_center = (avatar.center().y - line.center().y).abs();
    assert!(
        off_center <= gpui::px(1.),
        "the avatar {avatar:?} is centered on the line {line:?}"
    );
    assert!(
        avatar.right() <= line.left(),
        "the avatar {avatar:?} is left of the line {line:?}"
    );
}

#[gpui::test]
fn a_new_thread_holds_only_the_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);
    cx.simulate_input("Hello");
    cx.run_until_parked();

    assert_eq!(transcript(&view, cx), "Hello");
    let first = character(&view, 0, cx);
    assert_eq!(first.top(), editor_bounds(&view, cx).top());
}

#[gpui::test]
fn the_avatar_sits_beside_the_first_line_of_the_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    view.update_in(cx, |view, window, cx| {
        view.set_draft("First line\nSecond line", window, cx);
    });
    cx.run_until_parked();

    let first = character(&view, 0, cx);
    let second = character(&view, "First line\n".len(), cx);
    assert_beside(bounds(cx, "composer-avatar".to_owned()), first);
    assert_eq!(second.left(), first.left());
    assert_eq!(second.top(), first.bottom());
}

#[gpui::test]
fn a_sent_message_has_the_avatar_beside_its_first_line(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the project");
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    assert!(transcript(&view, cx).starts_with("Check the project\n\nDone."));
    let first = character(&view, 0, cx);
    assert_beside(bounds(cx, "user-avatar".to_owned()), first);
    let reply = character(&view, "Check the project\n\n".len(), cx);
    assert_eq!(reply.left(), first.left());
}

#[gpui::test]
fn a_sent_message_starting_with_a_heading_keeps_its_avatar(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("## Check the project\nThe parser is first.");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    until(cx, |cx| shows(cx, "heading".to_owned()));
    let heading = bounds(cx, "heading".to_owned());
    let avatar = bounds(cx, "user-avatar".to_owned());
    assert!(heading.top() <= avatar.top() && avatar.bottom() <= heading.bottom());
}

#[gpui::test]
fn the_draft_after_messages_starts_a_line_below_them_with_its_avatar(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the project");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    view.update_in(cx, |view, window, cx| view.set_draft("Next", window, cx));
    cx.run_until_parked();

    let text = transcript(&view, cx);
    let draft_start = text.len() - "Next".len();
    let last = character(&view, text.rfind("Done.").unwrap(), cx);
    let draft = character(&view, draft_start, cx);
    assert_eq!(draft.top(), last.bottom() + last.size.height);
    assert_beside(bounds(cx, "composer-avatar".to_owned()), draft);
}

#[gpui::test]
fn select_all_in_the_draft_selects_the_draft_and_then_the_thread(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Check the project");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Next idea\nwith two lines", window, cx);
    });
    cx.run_until_parked();
    let text = transcript(&view, cx);
    let draft_start = text.len() - "Next idea\nwith two lines".len();

    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), draft_start..text.len());

    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), 0..text.len());

    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), 0..text.len());
}

#[gpui::test]
fn select_all_in_the_transcript_follows_the_reference(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server
        .reply(answer("Run this:\n\n```sh\ncargo test\n```\n\nThen look."));
    let thread = env.answered("Check the project");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    let text = transcript(&view, cx);
    let message = 0.."Check the project".len();

    // In a message of the person: the message, then the thread.
    view.update_in(cx, |view, window, cx| view.move_caret_to(3, window, cx));
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), message);
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), 0..text.len());

    // In the agent's prose: the response, then the thread.
    let response =
        text.find("Run this:").unwrap()..text.find("Then look.").unwrap() + "Then look.".len();
    let prose = text.find("Then look.").unwrap() + 2;
    view.update_in(cx, |view, window, cx| view.move_caret_to(prose, window, cx));
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), response);
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), 0..text.len());

    // In a code block: its code, then the response, then the thread.
    let code = text.find("cargo test").unwrap();
    view.update_in(cx, |view, window, cx| {
        view.move_caret_to(code + 3, window, cx);
    });
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), code..code + "cargo test".len());
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), response);
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(selection(&view, cx), 0..text.len());
}

#[gpui::test]
fn the_draft_selection_survives_a_reply_arriving_above_it(cx: &mut TestAppContext) {
    let env = Env::new();
    let (reply, release) = held("The agent finished.");
    env.server.reply(reply);
    let thread = env.without_project();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    cx.simulate_input("Inspect the parser");
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());
    until(cx, |cx| {
        transcript(&view, cx).starts_with("Inspect the parser")
    });
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Old draft", window, cx);
    });
    cx.simulate_keystrokes("cmd-a");
    assert_eq!(view.read_with(cx, ThreadView::selected_text), "Old draft");

    release.notify_one();
    until(cx, |cx| {
        transcript(&view, cx).contains("The agent finished.")
    });
    cx.simulate_input("New draft");
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "New draft");
}
