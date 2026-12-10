//! The command palette (#178) in the GPUI test context: ⌘K, ⌃K, ⇧⌘P and the sidebar's magnifying
//! glass open and close it; the tabs and ⌘1 to ⌘4 choose what it searches; with nothing typed it
//! shows the quick actions and the recent threads, and typing filters them; ↩ opens a thread or a
//! file or runs a command; ⇥ and ⌘0 switch to the Ask mode, whose question the model answers in
//! the palette.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::fs;
use std::sync::{Arc, Mutex, mpsc};

use gpui::{Entity, Modifiers, TestAppContext, VisualTestContext};
use trama_app::TramaWindow;
use trama_app::command_palette::{
    ASK_HINT, Ask, CommandPalette, Scope,
    rows::{NO_THREADS, QUICK_ACTIONS, RECENT_FILES, RECENT_THREADS},
};
use trama_core::ThreadId;
use trama_fuzzy::PathIndex;

use crate::common::{Env, answer, anthropic, bounds, held, open_thread, shows, until};

fn modifier(key: &str) -> String {
    let modifier = if cfg!(target_os = "macos") {
        "cmd"
    } else {
        "ctrl"
    };
    format!("{modifier}-{key}")
}

fn current_palette(
    window: &Entity<TramaWindow>,
    cx: &VisualTestContext,
) -> Option<Entity<CommandPalette>> {
    window.read_with(cx, |window, _| window.command_palette().cloned())
}

fn open(window: &Entity<TramaWindow>, cx: &mut VisualTestContext) -> Entity<CommandPalette> {
    cx.simulate_keystrokes(&modifier("k"));
    until(cx, |cx| shows(cx, "command-palette".to_owned()));
    current_palette(window, cx).unwrap()
}

fn click(cx: &mut VisualTestContext, selector: &str) {
    let at = bounds(cx, selector.to_owned()).center();
    cx.simulate_click(at, Modifiers::none());
}

/// The palette's rows, as their main text.
fn labels(palette: &Entity<CommandPalette>, cx: &VisualTestContext) -> Vec<String> {
    palette.read_with(cx, |palette, _| {
        palette
            .rows()
            .iter()
            .map(|row| palette.row_label(row))
            .collect()
    })
}

fn rename(env: &Env, thread: ThreadId, title: &str) {
    let runtime = env.runtime().clone();
    let title = title.to_owned();
    env.tokio
        .block_on(
            env.host
                .spawn(async move { runtime.rename_thread(thread, title).await.unwrap() }),
        )
        .unwrap();
}

fn opened(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<ThreadId> {
    window.read_with(cx, |window, cx| {
        window
            .thread_view()
            .map(|view| view.read(cx).store().read(cx).thread())
    })
}

#[gpui::test]
fn the_keys_and_the_search_button_open_and_close_the_palette(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);

    for keys in [modifier("k"), "ctrl-k".to_owned(), modifier("shift-p")] {
        cx.simulate_keystrokes(&keys);
        until(cx, |cx| shows(cx, "command-palette".to_owned()));
        cx.simulate_keystrokes(&keys);
        until(cx, |cx| !shows(cx, "command-palette".to_owned()));
    }

    click(cx, "open-command-palette");
    until(cx, |cx| shows(cx, "command-palette".to_owned()));
    click(cx, "open-command-palette");
    until(cx, |cx| current_palette(&window, cx).is_none());

    open(&window, cx);
    cx.simulate_keystrokes("escape");
    until(cx, |cx| current_palette(&window, cx).is_none());
}

#[gpui::test]
fn the_tabs_and_their_keys_choose_what_the_palette_searches(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    let palette = open(&window, cx);
    let scope = |cx: &VisualTestContext| palette.read_with(cx, |palette, _| palette.scope());
    assert_eq!(scope(cx), Scope::All);

    for (key, expected) in [
        ("2", Scope::Threads),
        ("3", Scope::Commands),
        ("4", Scope::Files),
        ("1", Scope::All),
    ] {
        cx.simulate_keystrokes(&modifier(key));
        until(cx, |cx| scope(cx) == expected);
    }

    click(cx, "command-palette-tab-threads");
    until(cx, |cx| scope(cx) == Scope::Threads);
    assert_eq!(labels(&palette, cx), [NO_THREADS]);
}

#[gpui::test]
fn the_empty_palette_shows_the_quick_actions_and_the_threads_and_typing_filters_them(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let older = env.answered("Fix the parser");
    env.server.reply(answer("Done."));
    let newer = env.answered("Fix the lexer");
    rename(&env, older, "Parser fixes");
    rename(&env, newer, "Lexer fixes");
    let (window, cx) = env.open(cx);
    let palette = open(&window, cx);

    assert_eq!(
        labels(&palette, cx),
        [
            QUICK_ACTIONS,
            "New Thread",
            "Add Project",
            RECENT_THREADS,
            "Lexer fixes",
            "Parser fixes",
        ]
    );
    assert!(shows(cx, format!("command-palette-thread-{newer}")));
    assert_eq!(
        palette.read_with(cx, |palette, _| palette.selected()),
        Some(1),
        "the first quick action"
    );

    cx.simulate_input("parser");
    until(cx, |cx| labels(&palette, cx) == ["Threads", "Parser fixes"]);

    cx.simulate_keystrokes(&modifier("a"));
    cx.simulate_input("sidebar");
    until(cx, |cx| {
        labels(&palette, cx) == ["Commands", "Toggle Sidebar"]
    });
}

#[gpui::test]
fn choosing_a_thread_opens_it_and_a_command_runs(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let first = env.answered("Fix the parser");
    env.server.reply(answer("Done."));
    let second = env.answered("Fix the lexer");
    rename(&env, first, "Parser fixes");
    rename(&env, second, "Lexer fixes");
    let (window, cx) = env.open(cx);

    open(&window, cx);
    cx.simulate_input("parser");
    until(cx, |cx| {
        shows(cx, format!("command-palette-thread-{first}"))
    });
    cx.simulate_keystrokes("enter");
    until(cx, |cx| opened(&window, cx) == Some(first));
    assert!(current_palette(&window, cx).is_none());

    open(&window, cx);
    cx.simulate_input("lexer");
    until(cx, |cx| {
        shows(cx, format!("command-palette-thread-{second}"))
    });
    click(cx, &format!("command-palette-thread-{second}"));
    until(cx, |cx| opened(&window, cx) == Some(second));

    let palette = open(&window, cx);
    cx.simulate_input("toggle sidebar");
    until(cx, |cx| {
        labels(&palette, cx).contains(&"Toggle Sidebar".to_owned())
    });
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        window.read_with(cx, |window, _| !window.sidebar_open())
    });
}

#[gpui::test]
fn the_quick_actions_create_and_archive_threads(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);

    let palette = open(&window, cx);
    assert!(labels(&palette, cx).contains(&"Archive Thread".to_owned()));
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        opened(&window, cx).is_some_and(|opened| opened != thread)
    });
    let created = opened(&window, cx).unwrap();
    let in_project = env.summary_anywhere(created);
    assert_eq!(
        in_project.thread.workspace_id,
        env.summary(thread).thread.workspace_id,
        "New Thread starts in the open thread's project"
    );

    open_thread(&window, thread, cx);
    cx.simulate_keystrokes(&modifier("w"));
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window.sidebar().read(cx).data().thread(thread).is_none()
        })
    });
}

#[gpui::test]
fn the_add_project_quick_action_opens_the_folder_picker(cx: &mut TestAppContext) {
    let env = Env::new();
    let (window, cx) = env.open(cx);
    open(&window, cx);
    cx.simulate_keystrokes("down enter");
    until(cx, |cx| cx.did_prompt_for_paths());
    assert!(current_palette(&window, cx).is_none());

    let project = env.project();
    cx.simulate_path_prompt_response(move |options| {
        assert!(options.directories);
        assert!(!options.files);
        Some(vec![project])
    });
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            !window.sidebar().read(cx).data().projects.is_empty()
        })
    });

    cx.simulate_keystrokes(&modifier("o"));
    until(cx, |cx| cx.did_prompt_for_paths());
    cx.simulate_path_prompt_response(|_| None);
}

#[gpui::test]
fn a_file_of_the_open_thread_opens_and_stays_among_the_recent_files(cx: &mut TestAppContext) {
    let env = Env::new();
    let file = env.project().join("notes #2%23.md");
    fs::write(&file, "# Notes\n").unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    // The recent files show for the checkout of the open thread, once the thread knows it.
    until(cx, |cx| {
        window.read_with(cx, |window, cx| {
            window
                .thread_view()
                .is_some_and(|view| view.read(cx).store().read(cx).place().is_some())
        })
    });

    let palette = open(&window, cx);
    cx.simulate_keystrokes(&modifier("4"));
    cx.simulate_input("notes");
    until(cx, |cx| {
        shows(cx, "command-palette-file-notes #2%23.md".to_owned())
    });
    assert_eq!(labels(&palette, cx), ["notes #2%23.md"]);
    cx.simulate_keystrokes("enter");
    until(cx, |cx| opened_file(&window, cx).is_some());
    assert!(cx.opened_url().is_none(), "the file opens in a tab (#200)");
    assert_eq!(
        opened_file(&window, cx).unwrap().canonicalize().unwrap(),
        file.canonicalize().unwrap()
    );

    let palette = open(&window, cx);
    let shown = labels(&palette, cx);
    assert_eq!(shown[..2], [RECENT_FILES, "notes #2%23.md"]);
    assert_eq!(
        palette.read_with(cx, |palette, _| {
            palette
                .selected()
                .map(|row| palette.row_label(&palette.rows()[row]))
        }),
        Some("New Thread".to_owned()),
        "the first quick action, not the recent file"
    );

    cx.simulate_keystrokes("escape");
    cx.dispatch_action(trama_app::ArchiveThread);
    until(cx, |cx| {
        window.read_with(cx, |window, _| window.thread_view().is_none())
    });
    click(cx, "open-command-palette");
    until(cx, |cx| shows(cx, "command-palette".to_owned()));
    let palette = current_palette(&window, cx).unwrap();
    assert!(
        !labels(&palette, cx)
            .iter()
            .any(|label| label == RECENT_FILES)
    );
}

#[gpui::test]
fn a_file_from_a_virtual_workspace_opens_in_its_member(cx: &mut TestAppContext) {
    let env = Env::new();
    let member = env.project();
    let file = member.join("service-notes.md");
    fs::write(&file, "# Notes\n").unwrap();
    let thread = env.tokio.block_on(async {
        let runtime = env.runtime();
        let workspace = runtime
            .create_virtual_workspace("Services", &[("api".to_owned(), member)])
            .await
            .unwrap();
        runtime
            .create_thread(workspace.opened.workspace.id)
            .await
            .unwrap()
            .id
    });
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    open(&window, cx);
    cx.simulate_keystrokes(&modifier("4"));
    cx.simulate_input("service-notes");
    until(cx, |cx| {
        shows(cx, "command-palette-file-service-notes.md".to_owned())
    });
    cx.simulate_keystrokes("enter");
    until(cx, |cx| opened_file(&window, cx).is_some());
    assert!(cx.opened_url().is_none(), "the file opens in a tab (#200)");
    assert_eq!(
        opened_file(&window, cx).unwrap().canonicalize().unwrap(),
        file.canonicalize().unwrap()
    );
}

#[gpui::test]
fn arriving_file_matches_keep_the_command_selected_with_the_arrow_keys(cx: &mut TestAppContext) {
    let (ready, gate) = mpsc::channel();
    let gate = Arc::new(Mutex::new(gate));
    let env = Env::with(|options| {
        options.with_file_index(move |root| {
            let _ = gate.lock().unwrap().recv();
            PathIndex::build(root)
        })
    });
    fs::write(env.project().join("toggle.md"), "").unwrap();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    let palette = open(&window, cx);
    cx.simulate_input("toggle");
    until(cx, |cx| labels(&palette, cx).len() >= 3);
    let selected = |cx: &VisualTestContext| {
        palette.read_with(cx, |palette, _| {
            palette
                .selected()
                .map(|row| palette.row_label(&palette.rows()[row]))
        })
    };
    let first = selected(cx);
    cx.simulate_keystrokes("down");
    let chosen = selected(cx);
    assert_ne!(first, chosen);
    ready.send(()).unwrap();
    until(cx, |cx| {
        shows(cx, "command-palette-file-toggle.md".to_owned())
    });
    assert_eq!(selected(cx), chosen);
    cx.simulate_keystrokes("up");
    assert_eq!(selected(cx), first);
}

#[gpui::test]
fn the_ask_mode_answers_in_the_palette_with_the_commands_it_names(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);
    open_thread(&window, thread, cx);
    let palette = open(&window, cx);
    let ask = |cx: &VisualTestContext| palette.read_with(cx, |palette, _| palette.ask().cloned());

    cx.simulate_keystrokes("tab");
    until(cx, |cx| ask(cx) == Some(Ask::Question));
    assert!(shows(cx, "command-palette-answer".to_owned()));
    assert!(
        palette.read_with(cx, |palette, _| palette.rows().is_empty()),
        "{ASK_HINT}"
    );
    cx.simulate_keystrokes(&modifier("0"));
    until(cx, |cx| ask(cx).is_none());
    cx.simulate_keystrokes(&modifier("0"));
    until(cx, |cx| ask(cx) == Some(Ask::Question));

    env.server.reply(answer(
        "Press ⌘N to start a new thread.\nCOMMANDS: trama_app::NewThread",
    ));
    cx.simulate_input("How do I start over?");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| matches!(ask(cx), Some(Ask::Answered(_))));
    let Some(Ask::Answered(answered)) = ask(cx) else {
        unreachable!()
    };
    assert_eq!(answered.text, "Press ⌘N to start a new thread.");
    assert_eq!(labels(&palette, cx), ["Suggested Commands", "New Thread"]);
    let request = env.server.requests().last().unwrap().json();
    assert!(
        request["system"]
            .as_str()
            .unwrap()
            .contains("- trama_app::NewThread: New Thread, keybinding:"),
        "{request}"
    );

    cx.simulate_keystrokes(&modifier("a"));
    cx.simulate_input("What else can I do?");
    until(cx, |cx| ask(cx) == Some(Ask::Question));
    let (stale_reply, release) = held("Old answer.\nCOMMANDS: trama_app::ToggleSidebar");
    let request_count = env.server.requests().len();
    env.server.reply(stale_reply);
    cx.simulate_keystrokes("enter");
    until(cx, |_| env.server.requests().len() > request_count);
    assert_eq!(ask(cx), Some(Ask::Thinking));

    env.server
        .reply(answer("Press ⌘N.\nCOMMANDS: trama_app::NewThread"));
    cx.update(|window, cx| {
        palette.update(cx, |palette, cx| {
            palette.set_query("How do I open a different thread?", window, cx);
            palette.confirm(cx);
        });
    });
    release.notify_one();
    until(
        cx,
        |cx| matches!(ask(cx), Some(Ask::Answered(answer)) if answer.text == "Press ⌘N."),
    );
    assert_eq!(labels(&palette, cx), ["Suggested Commands", "New Thread"]);
    cx.simulate_keystrokes("enter");
    until(cx, |cx| {
        opened(&window, cx).is_some_and(|opened| opened != thread)
    });
}

#[gpui::test]
fn the_ask_mode_uses_the_model_chosen_in_the_composer(cx: &mut TestAppContext) {
    let env = Env::new();
    env.server.always(
        "GET",
        "/v1/models",
        anthropic::listing(vec![
            anthropic::listed("claude-opus-5-5", 32_000),
            anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
    env.server.reply(answer("Done."));
    let thread = env.answered("Fix the parser");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    // The person chose another model for the next turn (L88), as the reference's
    // `ThreadView::selected_model`.
    view.update(cx, |view, cx| {
        view.store().update(cx, |store, cx| {
            store.choose_model(
                trama_runtime::ModelSpec::new("anthropic", "claude-haiku-4-5"),
                cx,
            );
        });
    });
    let palette = open(&window, cx);
    let ask = |cx: &VisualTestContext| palette.read_with(cx, |palette, _| palette.ask().cloned());
    cx.simulate_keystrokes("tab");
    until(cx, |cx| ask(cx) == Some(Ask::Question));

    env.server
        .reply(answer("Press ⌘N.\nCOMMANDS: trama_app::NewThread"));
    cx.simulate_input("How do I start over?");
    cx.simulate_keystrokes("enter");
    until(cx, |cx| matches!(ask(cx), Some(Ask::Answered(_))));

    let request = env.server.requests().last().unwrap().json();
    assert_eq!(request["model"], "claude-haiku-4-5", "{request}");
}

/// The file of the file pane's active tab (#200), where a file of the palette opens.
fn opened_file(window: &Entity<TramaWindow>, cx: &VisualTestContext) -> Option<std::path::PathBuf> {
    window.read_with(cx, |window, cx| {
        let pane = window.file_pane()?.read(cx);
        let tab = pane.active_tab()?.read(cx);
        Some(tab.file().root()?.join(&tab.file().path))
    })
}

#[gpui::test]
fn no_model_available_leads_to_the_llm_providers_settings(cx: &mut TestAppContext) {
    assert_missing_model_opens_settings(cx, false);
}

#[gpui::test]
fn the_missing_model_warning_opens_settings_with_tab_and_enter(cx: &mut TestAppContext) {
    assert_missing_model_opens_settings(cx, true);
}

fn assert_missing_model_opens_settings(cx: &mut TestAppContext, keyboard: bool) {
    // No provider has a key, so no model can answer.
    let env = Env::with(|options| {
        options.with_env(|name| {
            (name == "TRAMA_CLAUDE_ACP_EXECUTABLE").then(|| "/nonexistent/agent".to_owned())
        })
    });
    let (window, cx) = env.open(cx);
    let palette = open(&window, cx);
    let ask = |cx: &VisualTestContext| palette.read_with(cx, |palette, _| palette.ask().cloned());
    cx.simulate_keystrokes("tab");
    until(cx, |cx| ask(cx) == Some(Ask::Question));

    cx.simulate_input("How do I start over?");
    cx.simulate_keystrokes("enter");

    until(cx, |cx| matches!(ask(cx), Some(Ask::Failed(_))));
    let Some(Ask::Failed(reason)) = ask(cx) else {
        unreachable!()
    };
    assert!(
        reason.contains(trama_runtime::NO_MODEL_AVAILABLE),
        "{reason}"
    );
    if keyboard {
        cx.simulate_keystrokes("tab");
        assert!(matches!(ask(cx), Some(Ask::Failed(_))));
        cx.simulate_keystrokes("enter");
    } else {
        let link = bounds(cx, "command-palette-open-llm-providers".to_owned()).center();
        cx.simulate_click(link, gpui::Modifiers::none());
    }

    until(cx, |cx| {
        cx.update(|_, cx| trama_app::settings_window::current(cx))
            .is_some()
    });
}
