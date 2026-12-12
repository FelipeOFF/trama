//! Comments on files (#208, L138), in the GPUI test context: ⌥⌘M on a selection of a file tab, or
//! typing in the comment mode, opens a comment that joins the stack of comments not sent above the
//! composer, with its card under the line in the file; the comment button has the reference's
//! three states, with ⌘⌥C, ⌘⌥V and the right click's options; the comment survives a restart; and
//! the agent's reply joins the comment's chain in the file.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use gpui::{Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext};
use trama_app::file_tab::{CommentMode, FileTab};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::comments::{chains, kept};
use crate::common::{Env, answer, bounds, open_thread, running, shows, until};
use crate::file_pane::{active, choose, click, modifier, open_in_tree, write};

const MAIN: &str = "fn main() {\n    run();\n}\n";

/// Opens the thread with its Project panel and `main.rs` in a tab.
fn open_main<'a>(
    env: &Env,
    cx: &'a mut TestAppContext,
) -> (ThreadId, Entity<TramaWindow>, &'a mut VisualTestContext) {
    write(&env.project(), "main.rs", MAIN);
    write(&env.project(), "other.rs", "fn other() {}\n");
    env.server.reply(answer("Done."));
    let thread = env.answered("Look at the files");
    let (window, cx) = env.open(cx);
    cx.simulate_resize(gpui::size(gpui::px(1600.), gpui::px(960.)));
    open_thread(&window, thread, cx);
    cx.dispatch_action(trama_app::ToggleProjectPanel);
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.project_panel().read(cx).rows().len() > 1
        })
    });
    open_in_tree(&window, cx, "main.rs");
    (thread, window, cx)
}

fn view(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<ThreadView> {
    window.read_with(cx, |window, _| window.thread_view().cloned().unwrap())
}

fn tab(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Entity<FileTab> {
    active(window, cx).unwrap()
}

/// Selects the text in the file tab, with the focus in its editor.
fn select(window: &Entity<TramaWindow>, text: &str, cx: &mut VisualTestContext) {
    let tab = tab(window, cx);
    tab.update_in(cx, |tab, window, cx| {
        let start = tab.text(cx).unwrap().find(text).unwrap();
        tab.select_text(start..start + text.len(), window, cx);
        let editor = tab.editor().unwrap().clone();
        window.focus(&gpui::Focusable::focus_handle(&editor, cx), cx);
    });
}

/// The comments not sent, as the stack shows them: each excerpt and text.
fn stacked(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Vec<(String, String)> {
    view.read_with(cx, |view, cx| {
        view.pending_comments(cx)
            .into_iter()
            .map(|(_, quote, text)| (quote, text))
            .collect()
    })
}

fn first_key(view: &Entity<ThreadView>, cx: &VisualTestContext) -> String {
    view.read_with(cx, |view, cx| view.pending_comments(cx)[0].0.clone())
}

fn mode(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> CommentMode {
    tab(window, cx).read_with(cx, FileTab::comment_mode)
}

fn disk(root: &Path) -> String {
    fs::read_to_string(root.join("main.rs")).unwrap()
}

fn owned(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
    pairs
        .iter()
        .map(|(quote, text)| ((*quote).to_owned(), (*text).to_owned()))
        .collect()
}

#[gpui::test]
fn option_command_m_on_a_selection_opens_a_comment_in_the_file_and_in_the_stack(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (thread, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);

    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why here?");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("run()", "Why here?")])
    });
    let key = first_key(&view, cx);
    until(cx, |cx| {
        shows(cx, "pending-comments".to_owned()) && shows(cx, format!("comment-card-{key}"))
    });
    assert_eq!(disk(&env.project()), MAIN);
    until(cx, |_| {
        kept(&env, thread).iter().any(|group| {
            group.file.as_ref().is_some_and(|excerpt| {
                excerpt.path == "main.rs"
                    && excerpt.start == trama_core::TextPoint::new(2, 5)
                    && excerpt.end == trama_core::TextPoint::new(2, 10)
            })
        })
    });
}

#[gpui::test]
fn the_button_has_three_states_and_typing_in_the_comment_mode_comments(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    assert_eq!(mode(&window, cx), CommentMode::Shown);
    assert!(shows(cx, "toggle-comment-mode-off".to_owned()));

    // From the editing mode, a click enters the comment mode, where typing comments.
    click(cx, "toggle-comment-mode");
    until(cx, |cx| shows(cx, "toggle-comment-mode-on".to_owned()));
    select(&window, "main", cx);
    cx.simulate_input("x");
    until(cx, |cx| stacked(&view, cx) == owned(&[("main", "x")]));
    assert_eq!(disk(&env.project()), MAIN);

    // ⌘⌥C leaves the mode, and ⌘⌥V hides the comments and shows them again.
    let key = first_key(&view, cx);
    cx.simulate_keystrokes(&modifier("alt-c"));
    until(cx, |cx| mode(&window, cx) == CommentMode::Shown);
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| shows(cx, "toggle-comment-mode-hidden".to_owned()));
    assert!(!shows(cx, format!("comment-card-{key}")));
    assert_eq!(stacked(&view, cx).len(), 1);
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| {
        mode(&window, cx) == CommentMode::Shown && shows(cx, format!("comment-card-{key}"))
    });

    // From hidden, a click shows the comments in the comment mode.
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| mode(&window, cx) == CommentMode::Hidden);
    click(cx, "toggle-comment-mode");
    until(cx, |cx| mode(&window, cx) == CommentMode::On);

    // The mode is the window's, kept in the settings: another tab opens in it.
    let settings: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(env.settings_file()).unwrap()).unwrap();
    assert_eq!(
        settings["file_pane"]["comment_mode"],
        serde_json::json!(true)
    );
    open_in_tree(&window, cx, "other.rs");
    assert_eq!(mode(&window, cx), CommentMode::On);
}

#[gpui::test]
fn the_right_click_opens_the_comment_options(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, window, cx) = open_main(&env, cx);
    let right_click = |cx: &mut VisualTestContext| {
        let at = bounds(cx, "toggle-comment-mode".to_owned()).center();
        cx.simulate_mouse_down(at, MouseButton::Right, Modifiers::none());
        cx.simulate_mouse_up(at, MouseButton::Right, Modifiers::none());
        cx.run_until_parked();
        tab(&window, cx)
            .read_with(cx, |tab, _| tab.comment_options().cloned())
            .expect("the right click opens the options")
    };

    let options = right_click(cx);
    choose(&options, 0, cx);
    until(cx, |cx| mode(&window, cx) == CommentMode::On);
    let options = right_click(cx);
    choose(&options, 1, cx);
    until(cx, |cx| mode(&window, cx) == CommentMode::Hidden);
}

#[gpui::test]
fn the_comment_on_a_file_comes_back_after_a_restart(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, window, vcx) = open_main(&env, cx);
    let view = view(&window, vcx);
    select(&window, "run()", vcx);
    vcx.simulate_keystrokes(&modifier("alt-m"));
    vcx.simulate_input("Why here?");
    until(vcx, |_| {
        kept(&env, thread)
            .iter()
            .any(|group| group.file.is_some() && group.comments.len() == 1)
    });
    drop(view);

    let (window, cx) = crate::changes_support::restart(&env, vcx);
    open_thread(&window, thread, cx);
    let view = self::view(&window, cx);
    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("run()", "Why here?")])
    });
    until(cx, |cx| active(&window, cx).is_some());
    let key = first_key(&view, cx);
    until(cx, |cx| shows(cx, format!("comment-card-{key}")));
}

#[gpui::test]
fn the_agents_reply_joins_the_chain_of_the_comment_in_the_file(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why here?");
    until(cx, |cx| stacked(&view, cx).len() == 1);

    env.server.reply(answer(
        "<comment-reply>\n<file>main.rs</file>\n<quote>run()</quote>\nIt starts the loop.\n</comment-reply>",
    ));
    view.update_in(cx, ThreadView::send_comment);

    until(cx, |_| {
        chains(&env, thread)
            .iter()
            .any(|chain| chain.group.file.is_some() && chain.replies.len() == 1)
    });
    let sent = env
        .server
        .requests()
        .iter()
        .map(|request| request.json().to_string())
        .find(|body| body.contains("Why here?"))
        .unwrap();
    assert!(sent.contains("<file>main.rs</file>"), "{sent}");
    let chain = chains(&env, thread)
        .into_iter()
        .find(|chain| chain.group.file.is_some())
        .unwrap();
    let id = chain.group.id.unwrap();
    until(cx, |cx| shows(cx, format!("comment-entry-{id}-1")));
    assert!(stacked(&view, cx).is_empty());

    // In the transcript, the message's comments show the file and the chain with the reply.
    // The key names the message once the turn is recorded, not while it runs.
    until(cx, |cx| {
        !running(&view, cx) && crate::comments::comments_key(&view, cx).is_some()
    });
    let key = crate::comments::comments_key(&view, cx).unwrap();
    // The chevron's action, without a click that could land before the summary is laid out.
    view.update_in(cx, |view, window, cx| view.toggle_fold(&key, window, cx));
    until(cx, |cx| {
        shows(cx, "comments-file-0".to_owned()) && shows(cx, "comments-entry-0-1".to_owned())
    });
}

#[gpui::test]
fn option_command_m_on_lines_of_the_diff_opens_a_comment_with_their_prefixes(
    cx: &mut TestAppContext,
) {
    use crate::changes_support::{diff, open_changes, repository};
    let env = Env::new();
    let project = env.project();
    repository(&project, &[("a.txt", "one\ntwo\nthree\nfour\nfive\n")]);
    write(&project, "a.txt", "one\ntwo\nTHREE\nfour\nfive\n");
    let (window, cx) = open_changes(&env, cx);
    let tab = diff(&window, cx);
    until(cx, |cx| shows(cx, "diff-line-0-2-deleted".to_owned()));
    let view = view(&window, cx);

    click(cx, "diff-line-0-2-deleted");
    cx.simulate_keystrokes("shift-down");
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why upper case?");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("three\nTHREE", "Why upper case?")])
    });
    let key = first_key(&view, cx);
    until(cx, |cx| shows(cx, format!("diff-comment-{key}")));
    let thread = crate::changes_support::changes(&window, cx)
        .unwrap()
        .read_with(cx, |changes, _| changes.thread());
    until(cx, |_| {
        kept(&env, thread).iter().any(|group| {
            group.file.as_ref().is_some_and(|excerpt| {
                excerpt.diff.as_deref() == Some("branch")
                    && excerpt
                        .lines
                        .iter()
                        .filter(|line| line.selected)
                        .map(|line| (line.prefix, line.number))
                        .eq([(Some('-'), 3), (Some('+'), 3)])
            })
        })
    });

    // ⌘⌥V, as "Hide Comments", takes the cards out of the diff and puts them back.
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| !shows(cx, format!("diff-comment-{key}")));
    assert!(!tab.read_with(cx, |tab, _| tab.comments_shown()));
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| shows(cx, format!("diff-comment-{key}")));
}

#[gpui::test]
fn without_a_selection_the_comment_is_on_the_carets_paragraph(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    let tab = tab(&window, cx);
    tab.update_in(cx, |tab, window, cx| {
        let at = tab.text(cx).unwrap().find("run").unwrap();
        tab.select_text(at..at, window, cx);
        let editor = tab.editor().unwrap().clone();
        window.focus(&gpui::Focusable::focus_handle(&editor, cx), cx);
    });

    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why?");

    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("fn main() {\n    run();\n}", "Why?")])
    });
}

#[gpui::test]
fn escape_takes_the_file_comment_out_and_cmd_z_brings_it_back(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why here?");
    until(cx, |_| kept(&env, thread).len() == 1);

    cx.simulate_keystrokes("escape");

    until(cx, |cx| stacked(&view, cx).is_empty());
    until(cx, |_| kept(&env, thread).is_empty());
    cx.simulate_keystrokes(&modifier("z"));
    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("run()", "Why here?")])
    });
    until(cx, |_| kept(&env, thread).len() == 1);
    let key = first_key(&view, cx);
    until(cx, |cx| shows(cx, format!("comment-card-{key}")));
}
