//! The inline terminals of a thread (#146, L35) in the GPUI test context, with a real shell on
//! the runtime's pty: `!` at the start of a composer line and "Create Inline Terminal" open one in
//! the transcript, it runs what the person types, it goes to the background and comes back with
//! "Bring Inline", the sidebar counts the ones in the background, and "Stop All Terminals" ends
//! them.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::sync::Arc;

use gpui::{ClipboardItem, Entity, Focusable as _, Modifiers, VisualTestContext, rgb};
use tokio::sync::Notify;
use trama_app::terminal::{InlineTerminal, background_label, keystroke_bytes};
use trama_app::{ThreadView, TramaWindow};
use trama_core::ThreadId;

use crate::common::{Env, Piece, anthropic, bounds, shows, until};

/// A runtime whose interactive shell is `/bin/sh`.
fn env() -> Env {
    Env::with(|options| {
        options
            .with_env_vars([("PATH", "/usr/bin:/bin")])
            .with_setting("terminal.shell", "/bin/sh")
    })
}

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

/// An empty thread of the project, open in the window.
fn opened<'a>(
    env: &Env,
    cx: &'a mut gpui::TestAppContext,
) -> (
    Entity<TramaWindow>,
    Entity<ThreadView>,
    ThreadId,
    &'a mut VisualTestContext,
) {
    env.workspace_checkout();
    let workspace = env.workspace();
    let runtime = env.runtime().clone();
    let thread = env
        .tokio
        .block_on(async move { runtime.create_thread(workspace).await })
        .unwrap()
        .id;
    let (window, cx) = env.open(cx);
    until(cx, |cx| shows(cx, format!("thread-{thread}")));
    let view = open_thread(&window, thread, cx);
    (window, view, thread, cx)
}

fn terminals(view: &Entity<ThreadView>, cx: &VisualTestContext) -> Vec<Entity<InlineTerminal>> {
    view.read_with(cx, |view, cx| view.terminals().read(cx).all().to_vec())
}

fn screen(terminal: &Entity<InlineTerminal>, cx: &VisualTestContext) -> String {
    terminal.read_with(cx, |terminal, _| terminal.screen_text())
}

#[track_caller]
fn click(cx: &mut VisualTestContext, selector: String) {
    until(cx, |cx| shows(cx, selector.clone()));
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
}

/// Waits for the one terminal of the view to open, focused in the transcript.
fn first_terminal(view: &Entity<ThreadView>, cx: &mut VisualTestContext) -> Entity<InlineTerminal> {
    until(cx, |cx| terminals(view, cx).len() == 1);
    let terminal = terminals(view, cx).remove(0);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| shows(cx, format!("inline-terminal-{id}")));
    terminal
}

#[gpui::test]
fn a_bang_at_the_start_of_a_composer_line_opens_a_shell_that_runs_what_the_person_types(
    cx: &mut gpui::TestAppContext,
) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("!");

    let terminal = first_terminal(&view, cx);
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
    let focused = cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window));
    assert!(focused, "the new terminal takes the focus");
    let info = terminal.read_with(cx, |terminal, _| terminal.info().clone());
    assert_eq!(
        info.dir.canonicalize().unwrap(),
        env.project().canonicalize().unwrap()
    );

    cx.simulate_input("echo sum=$((40+2))");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| screen(&terminal, cx).contains("sum=42"));
    // The keys went to the shell, not to the composer.
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}

#[gpui::test]
fn a_bang_inside_a_composer_line_is_typed(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("Hi!");

    assert_eq!(view.read_with(cx, ThreadView::draft_text), "Hi!");
    assert!(terminals(&view, cx).is_empty());
}

#[gpui::test]
fn escape_hands_the_focus_back_to_the_composer(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);

    cx.simulate_keystrokes("escape");

    let focused = cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window));
    assert!(!focused, "the terminal let the focus go");
    cx.simulate_input("after");
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "after");
}

#[gpui::test]
fn the_transcript_menu_creates_an_inline_terminal(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);

    // The checkout arrives separately from the transcript and can move the menu item.
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).can_start_review())
    });
    let at = bounds(cx, "transcript-editor".to_owned()).center();
    view.update(cx, |view, cx| view.open_thread_menu(0, at, cx));
    // The click lands where the item was last drawn; an item that arrives late, as "Start
    // Review" with the checkout, moves the ones below it, so the click waits for the menu to
    // keep its place over a frame (#180).
    let item = "thread-menu-create-inline-terminal".to_owned();
    let mut drawn = None;
    until(cx, |cx| {
        let now = shows(cx, item.clone()).then(|| bounds(cx, item.clone()));
        let settled = now.is_some() && now == drawn;
        drawn = now;
        settled
    });
    click(cx, item);
    assert!(!view.read_with(cx, |view, _| view.thread_menu_open()));

    // The shell opens, or the thread says why it could not.
    until(cx, |cx| {
        !terminals(&view, cx).is_empty()
            || view.read_with(cx, |view, cx| view.terminals().read(cx).error().is_some())
    });
    assert_eq!(
        view.read_with(cx, |view, cx| view
            .terminals()
            .read(cx)
            .error()
            .map(str::to_owned)),
        None
    );
    let terminal = first_terminal(&view, cx);
    assert!(terminal.read_with(cx, |terminal, _| terminal.info().running));
}

#[gpui::test]
fn a_terminal_in_the_background_leaves_the_transcript_until_it_is_brought_inline(
    cx: &mut gpui::TestAppContext,
) {
    let env = env();
    let (_window, view, thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    assert!(shows(cx, "background-terminals-button".to_owned()));

    view.update_in(cx, |view, window, cx| {
        view.terminals().update(cx, |terminals, cx| {
            terminals.set_background(id, true, cx);
        });
        view.toggle_terminal_menu(window, cx);
    });

    until(cx, |cx| !shows(cx, format!("inline-terminal-{id}")));
    until(cx, |cx| {
        shows(cx, format!("thread-background-terminals-status-{thread}-1"))
    });
    assert_eq!(background_label(1), "1 background terminal running");
    assert_eq!(background_label(2), "2 background terminals running");
    assert_eq!(env.runtime().background_terminals(thread), 1);

    assert!(shows(cx, format!("background-terminal-{id}")));
    click(cx, format!("bring-inline-{id}"));

    until(cx, |cx| shows(cx, format!("inline-terminal-{id}")));
    until(cx, |cx| {
        !shows(cx, format!("thread-background-terminals-status-{thread}-1"))
    });
    let focused = cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window));
    assert!(focused, "the terminal brought inline takes the focus");
    // The shell kept its state while it was in the background.
    cx.simulate_input("echo back=$((3*3))");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| screen(&terminal, cx).contains("back=9"));
}

#[gpui::test]
fn stop_all_terminals_ends_the_thread_shells(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let inline = first_terminal(&view, cx);
    let inline_id = inline.read_with(cx, |terminal, _| terminal.id());
    click(cx, format!("terminal-to-background-{inline_id}"));
    until(cx, |cx| {
        inline.read_with(cx, |terminal, _| terminal.info().background)
            && !shows(cx, format!("inline-terminal-{inline_id}"))
    });
    // A second shell, from the composer again.
    view.update_in(cx, ThreadView::focus_composer);
    cx.simulate_input("!");
    // The new shell takes focus after it opens, which would dismiss a menu opened earlier.
    until(cx, |cx| {
        let Some(second) = terminals(&view, cx)
            .into_iter()
            .find(|terminal| terminal.read_with(cx, |terminal, _| terminal.id() != inline_id))
        else {
            return false;
        };
        let (id, focus, running) = second.read_with(cx, |terminal, cx| {
            (
                terminal.id(),
                terminal.focus_handle(cx),
                terminal.info().running,
            )
        });
        running
            && shows(cx, format!("inline-terminal-{id}"))
            && cx.update(|window, _| focus.is_focused(window))
    });

    click(cx, "background-terminals-button".to_owned());
    click(cx, "stop-all-terminals".to_owned());

    until(cx, |cx| {
        terminals(&view, cx)
            .iter()
            .all(|terminal| !terminal.read_with(cx, |terminal, _| terminal.info().running))
    });
    assert_eq!(env.runtime().background_terminals(thread), 0);
    assert!(!shows(cx, "background-terminals-button".to_owned()));
    let ended = terminals(&view, cx).remove(0);
    let ended_id = ended.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| shows(cx, format!("terminal-ended-{ended_id}")));
}

#[gpui::test]
fn the_terminal_takes_the_width_of_the_transcript(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);

    until(cx, |cx| {
        terminal.read_with(cx, |terminal, _| terminal.info().size.columns) != 80
    });
    cx.simulate_input("stty size");
    cx.simulate_keystrokes("enter");

    // On a loaded machine the layout can settle in more than one resize, so the answer is
    // compared with the size the terminal has when the shell prints it.
    until(cx, |cx| {
        let size = terminal.read_with(cx, |terminal, _| terminal.info().size);
        size.columns != 80
            && screen(&terminal, cx).contains(&format!("{} {}", size.rows, size.columns))
    });
}

#[gpui::test]
fn a_new_terminal_opens_in_place_of_the_draft_beside_the_avatar_with_the_focus_border(
    cx: &mut gpui::TestAppContext,
) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());

    until(cx, |cx| shows(cx, format!("terminal-focus-border-{id}")));
    let card = bounds(cx, format!("inline-terminal-{id}"));
    let header = bounds(cx, format!("terminal-header-controls-{id}"));
    let avatar = bounds(cx, "composer-avatar".to_owned());
    assert!(avatar.right() <= card.left());
    assert!(
        (avatar.center().y - header.center().y).abs() <= gpui::px(2.),
        "the avatar sits beside the card's header: {avatar:?} {header:?}"
    );

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, format!("terminal-focus-border-{id}")));
}

#[gpui::test]
fn pin_and_bookmark_shortcuts_yield_to_the_focused_terminal(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _, cx) = opened(&env, cx);
    let available = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| {
            let focus = window.focused(cx).unwrap();
            [
                window
                    .highest_precedence_binding_for_action_in(
                        &trama_app::ToggleThreadPinned,
                        &focus,
                    )
                    .is_some(),
                window
                    .highest_precedence_binding_for_action_in(
                        &trama_app::ToggleThreadBookmarked,
                        &focus,
                    )
                    .is_some(),
            ]
        })
    };
    assert_eq!(available(cx), [true, true]);

    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| shows(cx, format!("terminal-focus-border-{id}")));
    assert_eq!(available(cx), [false, false]);

    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, format!("terminal-focus-border-{id}")));
    assert_eq!(available(cx), [true, true]);
}

#[gpui::test]
fn a_terminal_and_avatar_stay_visible_above_a_draft_starting_with_an_attachment(
    cx: &mut gpui::TestAppContext,
) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());

    view.update_in(cx, |view, window, cx| {
        view.set_draft("[Log](attachment://log)\nRead the log", window, cx);
    });
    until(cx, |cx| shows(cx, "attachment".to_owned()));

    let attachment = bounds(cx, "attachment".to_owned());
    let avatar = bounds(cx, "composer-avatar".to_owned());
    let card = bounds(cx, format!("inline-terminal-{id}"));
    assert!(avatar.right() <= card.left());
    assert!(card.top() <= avatar.top() && avatar.bottom() <= card.bottom());
    assert!(card.bottom() <= attachment.top());
}

#[gpui::test]
fn the_header_names_the_shell_and_its_chevron_folds_the_screen(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    assert_eq!(
        terminal.read_with(cx, |terminal, _| terminal.info().title.clone()),
        "sh"
    );
    let unfolded = bounds(cx, format!("inline-terminal-{id}"));
    assert!(shows(cx, format!("terminal-{id}-row-0")));

    click(cx, format!("terminal-fold-{id}"));

    until(cx, |cx| !shows(cx, format!("terminal-{id}-row-0")));
    assert!(terminal.read_with(cx, |terminal, _| terminal.folded()));
    until(cx, |cx| {
        bounds(cx, format!("inline-terminal-{id}")).size.height < unfolded.size.height / 2.
    });

    click(cx, format!("terminal-fold-{id}"));

    until(cx, |cx| shows(cx, format!("terminal-{id}-row-0")));
    assert!(terminal.read_with(cx, |terminal, _| terminal.info().running));
}

#[gpui::test]
fn switch_terminal_opens_a_shell_in_a_project_or_brings_another_terminal(
    cx: &mut gpui::TestAppContext,
) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let first = first_terminal(&view, cx);
    let first_id = first.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| {
        view.read_with(cx, |view, cx| view.store().read(cx).place().is_some())
    });
    let project = view.read_with(cx, |view, cx| {
        view.store()
            .read(cx)
            .place()
            .and_then(|place| place.project.clone())
            .unwrap()
    });

    click(cx, format!("terminal-switch-{first_id}"));
    click(cx, format!("switch-new-terminal-{project}"));

    until(cx, |cx| terminals(&view, cx).len() == 2);
    let second = terminals(&view, cx).remove(1);
    let second_id = second.read_with(cx, |terminal, _| terminal.id());
    until(cx, |cx| {
        cx.update(|window, cx| second.focus_handle(cx).is_focused(window))
    });
    assert_eq!(
        second
            .read_with(cx, |terminal, _| terminal.info().dir.clone())
            .canonicalize()
            .unwrap(),
        env.project().canonicalize().unwrap()
    );
    view.update(cx, |view, cx| {
        view.terminals().update(cx, |terminals, cx| {
            terminals.set_background(first_id, true, cx);
        });
    });
    until(cx, |cx| !shows(cx, format!("inline-terminal-{first_id}")));

    click(cx, format!("terminal-switch-{second_id}"));
    assert!(!shows(cx, format!("switch-terminal-{second_id}")));
    click(cx, format!("switch-terminal-{first_id}"));

    until(cx, |cx| shows(cx, format!("inline-terminal-{first_id}")));
    until(cx, |cx| {
        cx.update(|window, cx| first.focus_handle(cx).is_focused(window))
    });
}

#[gpui::test]
fn the_esc_badge_leaves_the_terminal_and_focuses_it_again(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    let focused = |cx: &mut VisualTestContext| {
        cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window))
    };
    until(cx, focused);

    click(cx, format!("terminal-escape-{id}"));

    assert!(!focused(cx));
    cx.simulate_input("typed");
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "typed");

    click(cx, format!("terminal-escape-{id}"));

    assert!(focused(cx));
}

#[gpui::test]
fn a_click_on_the_screen_gives_the_terminal_the_focus(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    cx.simulate_keystrokes("escape");
    until(cx, |cx| !shows(cx, format!("terminal-focus-border-{id}")));

    click(cx, format!("terminal-{id}-row-3"));

    until(cx, |cx| shows(cx, format!("terminal-focus-border-{id}")));
    cx.simulate_input("echo clicked=$((2+3))");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| screen(&terminal, cx).contains("clicked=5"));
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}

#[gpui::test]
fn send_to_background_takes_the_terminal_out_of_the_transcript(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());

    click(cx, format!("terminal-to-background-{id}"));

    until(cx, |cx| !shows(cx, format!("inline-terminal-{id}")));
    assert_eq!(env.runtime().background_terminals(thread), 1);
    // The draft has the avatar again.
    until(cx, |cx| shows(cx, "composer-avatar".to_owned()));
}

#[test]
fn keystrokes_become_the_bytes_a_terminal_sends() {
    let bytes = |source: &str, app_cursor: bool| {
        keystroke_bytes(
            &gpui::Keystroke::parse(Box::leak(source.into())).unwrap(),
            app_cursor,
        )
    };
    assert_eq!(bytes("a", false), Some(b"a".to_vec()));
    assert_eq!(bytes("enter", false), Some(b"\r".to_vec()));
    assert_eq!(bytes("backspace", false), Some(vec![0x7f]));
    assert_eq!(bytes("ctrl-c", false), Some(vec![3]));
    assert_eq!(bytes("ctrl-d", false), Some(vec![4]));
    assert_eq!(bytes("tab", false), Some(b"\t".to_vec()));
    assert_eq!(bytes("shift-tab", false), Some(b"\x1b[Z".to_vec()));
    assert_eq!(bytes("up", false), Some(b"\x1b[A".to_vec()));
    assert_eq!(bytes("up", true), Some(b"\x1bOA".to_vec()));
    assert_eq!(bytes("left", false), Some(b"\x1b[D".to_vec()));
    assert_eq!(bytes("escape", false), Some(b"\x1b".to_vec()));
    assert_eq!(bytes("delete", false), Some(b"\x1b[3~".to_vec()));
    assert_eq!(bytes("space", false), Some(b" ".to_vec()));
    assert_eq!(bytes("cmd-c", false), None);
    assert_eq!(bytes("alt-backspace", false), Some(b"\x1b\x7f".to_vec()));
    assert_eq!(bytes("home", false), Some(b"\x1b[H".to_vec()));
    assert_eq!(bytes("ctrl-space", false), Some(vec![0]));
    assert_eq!(bytes("ctrl-[", false), Some(vec![0x1b]));
    assert_eq!(bytes("ctrl-\\", false), Some(vec![0x1c]));
    assert_eq!(bytes("ctrl-]", false), Some(vec![0x1d]));
    assert_eq!(bytes("ctrl-f1", false), None);
    assert_eq!(bytes("f1", false), None);
}

#[gpui::test]
fn the_menu_scrolls_to_an_inline_terminal_and_stops_one_process(cx: &mut gpui::TestAppContext) {
    let env = env();
    let release = Arc::new(Notify::new());
    let catalog = anthropic::listing(vec![anthropic::listed("claude-opus-5-5", 32_000)]);
    let mut delayed = catalog.clone();
    delayed.body.insert(0, Piece::Wait(release.clone()));
    env.server.always("GET", "/v1/models", delayed);
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    let id = terminal.read_with(cx, |terminal, _| terminal.id());
    view.update_in(cx, ThreadView::focus_composer);
    cx.simulate_input("draft");

    // The model chip moves the terminal button when the catalog reaches the composer.
    until(cx, |_| !env.server.fixed_requests().is_empty());
    env.server.always("GET", "/v1/models", catalog);
    release.notify_one();
    until(cx, |cx| {
        view.read_with(cx, |view, cx| {
            view.store().read(cx).model_efforts().is_some()
        }) && shows(cx, "model-selector-claude-opus-5-5".to_owned())
    });
    click(cx, "background-terminals-button".to_owned());
    assert!(view.read_with(cx, |view, _| view.terminal_menu_open()));
    click(cx, "background-terminals-button".to_owned());
    assert!(!view.read_with(cx, |view, _| view.terminal_menu_open()));
    click(cx, "background-terminals-button".to_owned());
    click(cx, format!("scroll-to-terminal-{id}"));

    let focused = cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window));
    assert!(focused, "Scroll to Terminal hands it the focus");
    assert!(!view.read_with(cx, |view, _| view.terminal_menu_open()));
    cx.simulate_keystrokes("escape");
    cx.simulate_input(" preserved");
    assert_eq!(
        view.read_with(cx, ThreadView::draft_text),
        "draft preserved"
    );

    click(cx, "background-terminals-button".to_owned());
    click(cx, format!("stop-process-{id}"));
    until(cx, |cx| {
        !terminal.read_with(cx, |terminal, _| terminal.info().running)
    });
}

#[gpui::test]
fn a_paste_goes_to_the_focused_shell(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);

    cx.write_to_clipboard(ClipboardItem::new_string(
        "echo pasted=$((5+5))\n".to_owned(),
    ));
    cx.simulate_keystrokes("cmd-v");

    until(cx, |cx| screen(&terminal, cx).contains("pasted=10"));
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}

#[gpui::test]
fn the_screen_draws_the_program_colors(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);

    terminal.read_with(cx, |terminal, _| {
        terminal.write(
            b"clear; printf '\\033[31mR\\033[0m\\033[91mB\\033[38;5;196mI\\033[38;5;244mG\\033[38;2;1;2;3mS\\033[2mD\\033[0mN\\n'\r",
        );
    });
    until(cx, |cx| screen(&terminal, cx).contains("RBIGSDN"));

    let row = screen(&terminal, cx)
        .lines()
        .position(|line| line.starts_with("RBIGSDN"))
        .unwrap();
    let at = |column| terminal.read_with(cx, |terminal, _| terminal.color_at(row, column));
    assert_eq!(at(0), Some(rgb(0x00e0_6c75).into()));
    assert_eq!(at(1), Some(rgb(0x00ff_7a85).into()));
    assert_eq!(at(2), Some(rgb(0x00ff_0000).into()));
    assert_eq!(at(3), Some(rgb(0x0080_8080).into()));
    assert_eq!(at(4), Some(rgb(0x0001_0203).into()));
    assert!(at(5).is_some(), "the dim text has its own tone");
    assert_eq!(at(6), None);
}

#[gpui::test]
fn a_shell_that_cannot_start_says_why(cx: &mut gpui::TestAppContext) {
    let env = Env::with(|options| options.with_setting("terminal.shell", "/bin/does-not-exist"));
    let (_window, view, _thread, cx) = opened(&env, cx);

    cx.simulate_input("!");

    until(cx, |cx| shows(cx, "terminal-error".to_owned()));
    assert!(terminals(&view, cx).is_empty());
}

#[gpui::test]
fn tab_stays_in_the_composer_and_in_the_terminal(cx: &mut gpui::TestAppContext) {
    let env = env();
    let (_window, view, _thread, cx) = opened(&env, cx);
    // The window moves the focus with ⇥ (#167), but not out of the composer: there ⇥ indents,
    // as the reference's composer does, and ⇧⇥ takes the indent back (#180).
    cx.simulate_input("a");
    cx.simulate_keystrokes("tab");
    cx.simulate_input("b");
    let indented = view.read_with(cx, ThreadView::draft_text);
    assert!(
        indented.starts_with("a ") || indented.starts_with("a\t"),
        "{indented:?}"
    );
    assert!(indented.ends_with('b'), "{indented:?}");
    cx.simulate_keystrokes("shift-tab");
    cx.simulate_input("c");
    let draft = view.read_with(cx, ThreadView::draft_text);
    assert!(draft.ends_with("bc"), "{draft:?}");

    view.update_in(cx, |view, window, cx| view.set_draft("", window, cx));
    cx.simulate_input("!");
    let terminal = first_terminal(&view, cx);
    for keys in ["tab", "shift-tab"] {
        cx.simulate_keystrokes(keys);
        let focused = cx.update(|window, cx| terminal.focus_handle(cx).is_focused(window));
        assert!(focused, "{keys} goes to the shell");
    }
    assert_eq!(view.read_with(cx, ThreadView::draft_text), "");
}
