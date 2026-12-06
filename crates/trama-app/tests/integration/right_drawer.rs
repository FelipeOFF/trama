//! The right-side drawer with one panel at a time (L152), in the GPUI test context: its header's
//! four buttons, "Toggle Right Sidebar" choosing the Changes panel on a thread with changes and the
//! Project panel on one without, the Highlights panel only on a thread with highlights, and the
//! panel and the width coming back after a restart.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use serde_json::{Value, json};
use trama_app::LocalAccount;
use trama_app::right_drawer::RightPanel;
use trama_runtime::NewHighlight;

use crate::common::{Env, PERSON, answer, bounds, open_thread, open_window, shows, until};

const ANSWER: &str = "The parser reads one token at a time.";

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

fn git(dir: &Path, args: &[&str]) {
    let status = Command::new("git")
        .args([
            "-c",
            "user.name=Trama",
            "-c",
            "user.email=trama@example.com",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success(), "git {args:?}");
}

fn settings(env: &Env) -> Value {
    serde_json::from_str(&std::fs::read_to_string(env.settings_file()).unwrap()).unwrap()
}

fn panel_shown(cx: &mut VisualTestContext, panel: &str) -> bool {
    shows(cx, panel.to_owned())
}

#[gpui::test]
fn the_header_has_the_four_buttons_of_the_reference(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| shows(cx, "right-drawer".to_owned()));

    let drawer = bounds(cx, "right-drawer".to_owned());
    let highlights = bounds(cx, "toggle-highlights-panel".to_owned());
    let changes = bounds(cx, "toggle-changes-panel".to_owned());
    let project = bounds(cx, "toggle-project-panel".to_owned());
    let toggle = bounds(cx, "toggle-right-sidebar".to_owned());
    for button in [highlights, changes, project, toggle] {
        assert!(
            drawer.contains(&button.center()),
            "the button is in the drawer's header"
        );
    }
    assert!(highlights.center().x < changes.center().x);
    assert!(changes.center().x < project.center().x);
    assert!(project.center().x < toggle.center().x);
}

#[gpui::test]
fn the_drawer_toggle_opens_the_project_panel_on_a_thread_without_changes(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    assert!(!shows(cx, "right-drawer".to_owned()));

    cx.simulate_keystrokes(if cfg!(target_os = "macos") {
        "cmd-r"
    } else {
        "ctrl-r"
    });
    until(cx, |cx| panel_shown(cx, "project-panel"));
    assert_eq!(
        window.read_with(cx, |window, _| window.right_panel()),
        Some(RightPanel::Project)
    );
    assert!(!panel_shown(cx, "changes-panel"));
    assert!(!panel_shown(cx, "highlights-panel"));

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| !shows(cx, "right-drawer".to_owned()));
    // The panel chosen stays for the next time the drawer opens.
    click(cx, "toggle-right-sidebar");
    until(cx, |cx| panel_shown(cx, "project-panel"));
}

#[gpui::test]
fn the_drawer_toggle_opens_the_changes_panel_on_a_thread_with_changes(cx: &mut TestAppContext) {
    let env = Env::new();
    let project = env.project();
    std::fs::write(project.join("README.md"), "# Parser\n").unwrap();
    git(&project, &["init", "-q"]);
    git(&project, &["add", "."]);
    git(&project, &["commit", "-q", "-m", "First"]);
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    std::fs::write(project.join("parser.rs"), "fn parse() {}\n").unwrap();
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| panel_shown(cx, "changes-panel"));
    assert_eq!(
        window.read_with(cx, |window, _| window.right_panel()),
        Some(RightPanel::Changes)
    );
    assert!(!panel_shown(cx, "project-panel"));
}

#[gpui::test]
fn one_panel_shows_at_a_time_and_its_button_hides_the_drawer(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| panel_shown(cx, "project-panel"));
    click(cx, "toggle-changes-panel");
    until(cx, |cx| panel_shown(cx, "changes-panel"));
    assert!(!panel_shown(cx, "project-panel"));
    click(cx, "toggle-project-panel");
    until(cx, |cx| panel_shown(cx, "project-panel"));
    assert!(!panel_shown(cx, "changes-panel"));

    click(cx, "toggle-project-panel");
    until(cx, |cx| !shows(cx, "right-drawer".to_owned()));
    assert_eq!(window.read_with(cx, |window, _| window.right_panel()), None);

    // With the choice forgotten, the drawer's toggle chooses again.
    click(cx, "toggle-right-sidebar");
    until(cx, |cx| panel_shown(cx, "project-panel"));
}

#[gpui::test]
fn the_highlights_panel_opens_only_on_a_thread_with_highlights(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    window.update_in(cx, |window, native, cx| {
        window.toggle_highlights(native, cx);
    });
    cx.run_until_parked();
    assert!(!shows(cx, "right-drawer".to_owned()));
    assert!(!window.read_with(cx, |window, _| window.highlights_open()));

    let message = view.read_with(cx, |view, _| view.document().prompts[0].message);
    let runtime = env.runtime().clone();
    env.tokio
        .block_on(runtime.add_highlight(
            thread,
            NewHighlight {
                message,
                excerpt: "parser".to_owned(),
                offset: 13,
                note: None,
            },
        ))
        .unwrap();
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            !view.store().read(cx).highlights().is_empty()
        })
    });

    click(cx, "toggle-right-sidebar");
    until(cx, |cx| panel_shown(cx, "project-panel"));
    click(cx, "toggle-highlights-panel");
    until(cx, |cx| panel_shown(cx, "highlights-panel"));
    assert!(!panel_shown(cx, "project-panel"));
    assert!(window.read_with(cx, |window, _| window.highlights_open()));
}

#[gpui::test]
fn the_panel_and_the_width_come_back_after_a_restart(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer(ANSWER));
    let thread = env.answered("How does the parser work?");
    {
        let (window, cx) = env.open(cx);
        open_thread(&window, thread, cx);
        click(cx, "toggle-right-sidebar");
        until(cx, |cx| panel_shown(cx, "project-panel"));
        click(cx, "toggle-changes-panel");
        until(cx, |cx| panel_shown(cx, "changes-panel"));

        let handle = bounds(cx, "project-panel-resize-handle".to_owned()).center();
        cx.simulate_mouse_down(handle, gpui::MouseButton::Left, Modifiers::none());
        let to = gpui::point(handle.x - gpui::px(60.), handle.y);
        cx.simulate_mouse_move(
            gpui::point(handle.x - gpui::px(30.), handle.y),
            gpui::MouseButton::Left,
            Modifiers::none(),
        );
        cx.simulate_mouse_move(to, gpui::MouseButton::Left, Modifiers::none());
        cx.simulate_mouse_up(to, gpui::MouseButton::Left, Modifiers::none());
        until(cx, |_| settings(&env)["right_drawer"]["width"].is_i64());
    }
    let saved = settings(&env)["right_drawer"]["width"].as_i64().unwrap();
    assert!(
        (saved - 340).abs() <= 2,
        "the drawer grew by the drag: {saved}"
    );
    assert_eq!(settings(&env)["right_drawer"]["panel"], json!("changes"));
    assert_eq!(settings(&env)["right_drawer"]["open"], json!(true));

    let (window, cx) = open_window(
        cx,
        env.restarted_host(),
        Arc::new(LocalAccount::named(PERSON)),
    );
    assert_eq!(
        window.read_with(cx, |window, _| window.right_panel()),
        Some(RightPanel::Changes)
    );
    #[expect(
        clippy::cast_precision_loss,
        reason = "a width of a few hundred pixels"
    )]
    let saved = saved as f32;
    assert!((window.read_with(cx, |window, _| window.right_drawer_width()) - saved).abs() < 0.5);
    assert!(panel_shown(cx, "changes-panel"));
}
