//! The fork of a thread (L32, L39, #142), in the GPUI test context: ⌘⇧↩ and the send menu's
//! "Send to Fork" send the draft to a new fork, which opens; "Fork Thread" in the transcript's menu
//! forks through the message clicked; and "Start Review" opens a fork that walks through the changes.
//! The thread the fork came from does not change.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, answer, bounds, character, shows, until};

fn open_thread(
    window: &Entity<TramaWindow>,
    thread: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    let at = bounds(cx, format!("thread-{thread}")).center();
    cx.simulate_click(at, Modifiers::none());
    until(cx, |cx| open_is(window, thread, cx));
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn open_is(window: &Entity<TramaWindow>, thread: ThreadId, cx: &VisualTestContext) -> bool {
    window.read_with(cx, |window, cx| {
        window.thread_view().is_some_and(|view| {
            let store = view.read(cx).store().read(cx);
            store.thread() == thread && store.loaded()
        })
    })
}

/// The thread open in the window, once it is another than `origin`.
fn opened_fork(
    window: &Entity<TramaWindow>,
    origin: ThreadId,
    cx: &mut VisualTestContext,
) -> Entity<ThreadView> {
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.thread_view().is_some_and(|view| {
                let store = view.read(cx).store().read(cx);
                store.thread() != origin && store.loaded()
            })
        })
    });
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn thread_of(view: &Entity<ThreadView>, cx: &VisualTestContext) -> ThreadId {
    view.read_with(cx, |view, cx| view.store().read(cx).thread())
}

fn document(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, _| view.document().text.clone())
}

fn running(view: &Entity<ThreadView>, cx: &VisualTestContext) -> bool {
    view.read_with(cx, |view, cx| view.store().read(cx).is_running())
}

/// The texts of the thread's messages, as the runtime has them.
fn transcript(env: &Env, thread: ThreadId) -> Vec<String> {
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(env.host.spawn(async move {
            runtime
                .transcript(thread)
                .await
                .unwrap()
                .turns
                .into_iter()
                .flat_map(|record| record.messages)
                .flat_map(|message| message.content)
                .filter_map(|block| match block {
                    trama_core::ContentBlock::Text { text } if !text.starts_with('<') => Some(text),
                    _ => None,
                })
                .collect()
        }))
        .unwrap()
}

/// A thread whose prompts "First" and "Second" were answered "One" and "Two".
fn two_turns(env: &Env) -> ThreadId {
    env.server.reply(answer("One"));
    let thread = env.answered("First");
    env.server.reply(answer("Two"));
    env.prompt(thread, "Second");
    thread
}

#[gpui::test]
fn the_fork_keys_send_the_draft_to_a_new_fork_that_opens(cx: &mut TestAppContext) {
    let env = Env::new();
    let origin = two_turns(&env);
    env.server.reply(answer("Forked answer"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));
    let before = transcript(&env, origin);

    cx.simulate_input("Try another way");
    cx.simulate_keystrokes(trama_app::composer_settings::fork_keys());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        !running(&fork, cx) && document(&fork, cx).ends_with("Forked answer")
    });
    assert_eq!(
        document(&fork, cx),
        "First\n\nOne\n\nSecond\n\nTwo\n\nTry another way\n\nForked answer"
    );
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
    assert_eq!(transcript(&env, origin), before);
    let forked = thread_of(&fork, cx);
    assert_eq!(env.summary(forked).parent, Some(origin));
    assert!(shows(cx, format!("thread-{forked}")));
}

#[gpui::test]
fn a_prompt_refused_after_forking_stays_as_a_draft_in_the_fork(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let origin = env.answered("First");
    std::fs::write(
        env.settings_file(),
        serde_json::json!({
            "hooks": {
                "UserPromptSubmit": [{
                    "hooks": [{ "type": "command", "command": "echo refused >&2; exit 2" }]
                }]
            }
        })
        .to_string(),
    )
    .unwrap();
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("One"));
    cx.simulate_input("Try another way");
    cx.simulate_keystrokes(trama_app::composer_settings::fork_keys());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| shows(cx, "thread-error".to_owned()));
    assert_eq!(
        fork.read_with(cx, ThreadView::draft_text),
        "Try another way"
    );
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
    assert_eq!(transcript(&env, thread_of(&fork, cx)), ["First", "One"]);
}

#[gpui::test]
fn with_enter_sending_the_modifier_sends_to_the_fork_even_with_the_picker_open(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let origin = env.answered("First");
    std::fs::create_dir_all(env.runtime().instance().dir()).unwrap();
    std::fs::write(
        env.settings_file(),
        r#"{ "send_message_with_modifier": false }"#,
    )
    .unwrap();
    env.server.reply(answer("Forked answer"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("One"));

    cx.simulate_input("Elsewhere /arch");
    until(cx, |cx| shows(cx, "mention-item-/archive".to_owned()));
    cx.simulate_keystrokes(trama_app::composer_settings::send_keys());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        document(&fork, cx).ends_with("Elsewhere /arch\n\nForked answer")
    });
    assert_eq!(transcript(&env, origin), ["First", "One"]);
}

#[gpui::test]
fn send_to_fork_in_the_send_menu_sends_the_draft_to_a_new_fork(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let origin = env.answered("First");
    env.server.reply(answer("From the menu"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("One"));
    cx.simulate_input("Menu prompt");

    let send = bounds(cx, "send-button-enabled".to_owned()).center();
    cx.simulate_mouse_down(send, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(send, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "send-to-fork".to_owned()));
    let item = bounds(cx, "send-to-fork".to_owned()).center();
    cx.simulate_click(item, Modifiers::none());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        document(&fork, cx).ends_with("Menu prompt\n\nFrom the menu")
    });
    assert!(!shows(cx, "send-shortcut-menu".to_owned()));
    assert_eq!(transcript(&env, origin), ["First", "One"]);
}

#[gpui::test]
fn fork_thread_in_the_transcript_menu_forks_through_the_message_clicked(cx: &mut TestAppContext) {
    let env = Env::new();
    let origin = two_turns(&env);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("Two"));
    let before = transcript(&env, origin);

    let one = character(&view, 2, cx).center();
    cx.simulate_mouse_down(one, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(one, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "thread-menu".to_owned()));
    assert!(view.read_with(cx, |view, _| view.thread_menu_open()));
    let item = bounds(cx, "thread-menu-fork-thread".to_owned()).center();
    cx.simulate_click(item, Modifiers::none());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| document(&fork, cx) == "First");
    assert!(!fork.read_with(cx, |view, _| view.thread_menu_open()));
    assert_eq!(transcript(&env, origin), before);
    let forked = thread_of(&fork, cx);
    assert_eq!(transcript(&env, forked), ["First"]);
    assert_eq!(env.summary(forked).parent, Some(origin));
}

#[gpui::test]
fn start_review_opens_a_fork_that_walks_through_the_changes(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done"));
    let origin = env.answered("Change the parser");
    env.server.reply(answer("The walkthrough"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("Done"));
    until(cx, |cx| shows(cx, "open-land-menu".to_owned()));

    view.update_in(cx, |view, _, cx| {
        view.open_thread_menu(0, gpui::point(gpui::px(200.), gpui::px(120.)), cx);
    });
    until(cx, |cx| shows(cx, "thread-menu-start-review".to_owned()));
    let item = bounds(cx, "thread-menu-start-review".to_owned()).center();
    cx.simulate_click(item, Modifiers::none());

    let review = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        !running(&review, cx) && document(&review, cx).ends_with("The walkthrough")
    });
    let reviewed = thread_of(&review, cx);
    assert_eq!(
        transcript(&env, reviewed),
        [
            "Change the parser",
            "Done",
            trama_runtime::REVIEW_PROMPT,
            "The walkthrough"
        ]
    );
    assert_eq!(transcript(&env, origin), ["Change the parser", "Done"]);
    assert_eq!(env.summary(reviewed).parent, Some(origin));

    // A review offers no review of its own (L48), in the transcript's menu and in the sidebar's.
    until(cx, |cx| {
        review.read_with(cx, |view, cx| !view.store().read(cx).can_start_review())
    });
    review.update_in(cx, |view, _, cx| {
        view.open_thread_menu(0, gpui::point(gpui::px(200.), gpui::px(120.)), cx);
    });
    until(cx, |cx| {
        shows(cx, "thread-menu-create-inline-terminal".to_owned())
    });
    assert!(!shows(cx, "thread-menu-start-review".to_owned()));
    let row = bounds(cx, format!("thread-{reviewed}")).center();
    cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "sidebar-thread-menu".to_owned()));
    assert!(!shows(cx, "sidebar-start-review".to_owned()));
    // Nor a Merge, hidden where Start Review is (#160): the reference's
    // `can_start_review_or_land`.
    assert!(!shows(cx, "open-land-menu".to_owned()));
}

#[gpui::test]
fn start_review_from_the_sidebar_preserves_the_original_draft(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done"));
    let origin = env.answered("Change the parser");
    env.server.reply(answer("The walkthrough"));
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("Done"));

    cx.simulate_input("Keep this draft");
    let row = bounds(cx, format!("thread-{origin}")).center();
    cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::none());
    cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::none());
    until(cx, |cx| shows(cx, "sidebar-start-review".to_owned()));
    let item = bounds(cx, "sidebar-start-review".to_owned()).center();
    cx.simulate_click(item, Modifiers::none());

    let review = opened_fork(&window, origin, cx);
    until(cx, |cx| {
        !running(&review, cx) && document(&review, cx).ends_with("The walkthrough")
    });
    let reviewed = thread_of(&review, cx);
    assert_eq!(
        transcript(&env, reviewed),
        [
            "Change the parser",
            "Done",
            trama_runtime::REVIEW_PROMPT,
            "The walkthrough"
        ]
    );
    assert_eq!(transcript(&env, origin), ["Change the parser", "Done"]);
    assert_eq!(env.summary(reviewed).parent, Some(origin));
    let reopened = open_thread(&window, origin, cx);
    assert_eq!(
        reopened.read_with(cx, ThreadView::draft_text),
        "Keep this draft"
    );
}

#[gpui::test]
fn the_fork_keys_with_an_empty_draft_open_a_fork_with_no_new_message(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let origin = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("One"));

    cx.simulate_keystrokes(trama_app::composer_settings::fork_keys());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| document(&fork, cx) == "First\n\nOne");
    assert!(!running(&fork, cx));
    assert_eq!(transcript(&env, thread_of(&fork, cx)), ["First", "One"]);
}

#[test]
fn the_send_menu_shows_the_keys_that_send_to_the_fork() {
    use trama_app::composer_settings::{fork_label, modifier_label};
    assert_eq!(fork_label(false), modifier_label());
    let with_modifier = fork_label(true);
    assert!(with_modifier.contains('⇧'), "{with_modifier}");
}

#[gpui::test]
fn a_fork_tells_it_is_isolated_until_the_person_dismisses_it(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("One"));
    let origin = env.answered("First");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, origin, cx);
    until(cx, |cx| document(&view, cx).ends_with("One"));
    assert!(!shows(cx, "fork-introduction".to_owned()));

    cx.simulate_keystrokes(trama_app::composer_settings::fork_keys());

    let fork = opened_fork(&window, origin, cx);
    until(cx, |cx| shows(cx, "fork-introduction".to_owned()));
    assert!(fork.read_with(cx, ThreadView::shows_fork_introduction));
    let dismiss = bounds(cx, "dismiss-subthread-introduction".to_owned()).center();
    cx.simulate_click(dismiss, Modifiers::none());
    until(cx, |cx| !shows(cx, "fork-introduction".to_owned()));

    let forked = thread_of(&fork, cx);
    open_thread(&window, origin, cx);
    let again = open_thread(&window, forked, cx);
    cx.run_until_parked();
    assert!(!again.read_with(cx, ThreadView::shows_fork_introduction));
    // The dismissal stays in the settings file, as the reference's
    // `subthread_introduction_acknowledged`, and "Reset Fork Introduction" brings it back.
    assert!(
        trama_app::composer_settings::ComposerSettings::load(&env.settings_file())
            .fork_introduction_acknowledged
    );
    cx.simulate_input("/reset-fork-introduction");
    until(cx, |cx| {
        shows(cx, "mention-item-/reset-fork-introduction".to_owned())
    });
    cx.simulate_keystrokes("enter");
    until(cx, |cx| shows(cx, "fork-introduction".to_owned()));
    assert!(
        !trama_app::composer_settings::ComposerSettings::load(&env.settings_file())
            .fork_introduction_acknowledged
    );
    assert_eq!(
        (
            trama_app::FORK_INTRODUCTION_TITLE,
            trama_app::FORK_INTRODUCTION
        ),
        (
            "This fork is isolated from its parent thread",
            "It starts with an isolated copy of the parent thread"
        )
    );
}
