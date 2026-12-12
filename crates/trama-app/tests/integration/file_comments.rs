//! Comments on files (#208, L138), in the GPUI test context: ⌥⌘M on a selection of a file tab, or
//! typing in the comment mode, opens a comment that joins the stack of comments not sent above the
//! composer, with its card under the line in the file; the comment button has the reference's
//! three states, with ⌘⌥C, ⌘⌥V and the right click's options; the comment survives a restart; and
//! the agent's reply joins the comment's chain in the file.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::path::Path;

use gpui::{
    Entity, EntityInputHandler as _, Modifiers, MouseButton, TestAppContext, VisualTestContext,
};
use trama_app::file_tab::{CommentMode, FileTab};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;
use trama_runtime::{Settings, SettingsScope};

use crate::comments::{chains, kept};
use crate::common::{Env, answer, asked, bounds, held, open_thread, running, shows, until};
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
    until(cx, |cx| shows(cx, "project-entry-main.rs".to_owned()));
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

    // The workspace remembers the mode and another tab opens in it.
    assert_eq!(
        Settings::load([(
            SettingsScope::Workspace,
            env.project().join(".trama/settings.json"),
        )])
        .unwrap()
        .get::<bool>("file_pane.comment_mode")
        .unwrap(),
        Some(true)
    );
    assert_eq!(
        Settings::load([(SettingsScope::Instance, env.settings_file())])
            .unwrap()
            .get::<bool>("file_pane.comment_mode")
            .unwrap(),
        None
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
    until(cx, |cx| mode(&window, cx) == CommentMode::Hidden);
    let options = right_click(cx);
    choose(&options, 0, cx);
    until(cx, |cx| mode(&window, cx) == CommentMode::Shown);
}

#[gpui::test]
fn each_workspace_keeps_its_own_comment_mode(cx: &mut TestAppContext) {
    let env = Env::new();
    let other = env.dir.path().join("other-project");
    write(&other, "second.rs", "fn second() {}\n");
    env.server.reply(answer("Done."));
    let started = env.start_in(other.clone(), "Look at the second project");
    let second = started.thread();
    env.finish(started);
    write(
        &env.project(),
        ".trama/settings.json",
        r#"{"file_pane":{"comment_mode":true}}"#,
    );
    let (first, window, cx) = open_main(&env, cx);
    assert_eq!(mode(&window, cx), CommentMode::On);
    until(cx, |cx| shows(cx, format!("thread-{second}")));
    open_thread(&window, second, cx);
    until(cx, |cx| shows(cx, "project-entry-second.rs".to_owned()));
    open_in_tree(&window, cx, "second.rs");
    assert_eq!(mode(&window, cx), CommentMode::Shown);
    select(&window, "second", cx);
    cx.simulate_keystrokes(&modifier("alt-c"));
    until(cx, |cx| mode(&window, cx) == CommentMode::On);
    assert_eq!(
        Settings::load([(SettingsScope::Workspace, other.join(".trama/settings.json"))])
            .unwrap()
            .get::<bool>("file_pane.comment_mode")
            .unwrap(),
        Some(true)
    );
    cx.simulate_keystrokes(&modifier("alt-c"));
    until(cx, |cx| mode(&window, cx) == CommentMode::Shown);
    until(cx, |cx| shows(cx, format!("thread-{first}")));
    open_thread(&window, first, cx);
    until(cx, |cx| active(&window, cx).is_some());
    assert_eq!(mode(&window, cx), CommentMode::On);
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
fn an_edited_file_keeps_the_card_with_its_text_after_hiding_and_showing_comments(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let (_, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why here?");
    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("run()", "Why here?")])
    });
    let selector = format!("comment-card-{}", first_key(&view, cx));
    until(cx, |cx| shows(cx, selector.clone()));
    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| !shows(cx, selector.clone()));

    let edited = format!("// first line\n{MAIN}");
    write(&env.project(), "main.rs", &edited);
    let tab = tab(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |tab, cx| tab.text(cx).as_deref() == Some(&edited))
    });
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| shows(cx, selector.clone()));

    let editor = tab.read_with(cx, |tab, _| tab.editor().unwrap().clone());
    let start = edited.find("run()").unwrap();
    let target = editor.update_in(cx, |editor, window, cx| {
        let viewport = *editor.last_bounds().unwrap();
        editor
            .bounds_for_range(start..start + 1, viewport, window, cx)
            .unwrap()
    });
    assert!(bounds(cx, selector).origin.y >= target.bottom());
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

    // The summary becomes stable once the view uses the recorded message's ID.
    let key = format!("comments-{}", chain.delivered_in);
    let row = format!("comments-{key}");
    until(cx, |cx| {
        !running(&view, cx)
            && crate::comments::comments_key(&view, cx).as_deref() == Some(key.as_str())
            && shows(cx, row.clone())
    });
    click(cx, &row);
    until(cx, |cx| {
        shows(cx, "comments-file-0".to_owned()) && shows(cx, "comments-entry-0-1".to_owned())
    });
}

#[gpui::test]
fn a_file_comment_during_a_turn_arrives_once_in_the_queued_message(cx: &mut TestAppContext) {
    let env = Env::new();
    let (thread, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    let (waiting, release) = held("First finished.");
    env.server.reply(waiting);
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Keep running", window, cx);
        view.send(window, cx);
    });
    until(cx, |_| asked(&env, "Keep running"));
    select(&window, "run()", cx);
    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why run now?");
    until(cx, |cx| {
        stacked(&view, cx) == owned(&[("run()", "Why run now?")])
    });
    env.server.reply(answer(
        "<comment-reply>\n<file>main.rs</file>\nTo start the loop.\n</comment-reply>",
    ));
    view.update_in(cx, |view, window, cx| {
        view.set_draft("Review this call", window, cx);
        view.send(window, cx);
    });
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store().read(cx).queue() == ["Review this call\n1 comment"]
        })
    });
    assert!(!asked(&env, "Review this call"));
    release.notify_one();

    until(cx, |_| {
        chains(&env, thread)
            .iter()
            .any(|chain| chain.replies.len() == 1)
    });
    assert!(kept(&env, thread).is_empty());
    let deliveries = env
        .server
        .requests()
        .iter()
        .filter(|request| {
            let body = request.json().to_string();
            body.contains("Review this call") && body.contains("Why run now?")
        })
        .count();
    assert_eq!(deliveries, 1);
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

    // The display menu and ⌘⌥V control the same visibility.
    let menu = cx.update(|window, cx| {
        trama_app::diff_tab::display_options_menu(tab.downgrade(), window, cx)
    });
    choose(&menu, 2, cx);
    until(cx, |cx| !shows(cx, format!("diff-comment-{key}")));
    assert!(!tab.read_with(cx, |tab, _| tab.comments_shown()));
    let focus = tab.read_with(cx, gpui::Focusable::focus_handle);
    cx.update(|window, cx| window.focus(&focus, cx));
    cx.simulate_keystrokes(&modifier("alt-v"));
    until(cx, |cx| shows(cx, format!("diff-comment-{key}")));
}

#[gpui::test]
fn without_a_selection_the_comment_uses_the_syntax_at_the_caret(cx: &mut TestAppContext) {
    let env = Env::new();
    let (_, window, cx) = open_main(&env, cx);
    let view = view(&window, cx);
    let tab = tab(&window, cx);
    until(cx, |cx| {
        tab.read_with(cx, |tab, cx| {
            let editor = tab.editor().unwrap().read(cx);
            let buffer = editor.buffer().read(cx).snapshot(cx);
            buffer
                .as_singleton()
                .and_then(|buffer| {
                    let at = MAIN.find("run").unwrap() + 1;
                    buffer.syntax_ancestor(at..at)
                })
                .is_some()
        })
    });
    tab.update_in(cx, |tab, window, cx| {
        let at = tab.text(cx).unwrap().find("run").unwrap() + 1;
        tab.select_text(at..at, window, cx);
        let editor = tab.editor().unwrap().clone();
        window.focus(&gpui::Focusable::focus_handle(&editor, cx), cx);
    });

    cx.simulate_keystrokes(&modifier("alt-m"));
    cx.simulate_input("Why?");

    until(cx, |cx| stacked(&view, cx) == owned(&[("run()", "Why?")]));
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
