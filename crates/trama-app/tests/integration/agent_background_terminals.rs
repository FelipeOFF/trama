//! The agent's background commands in the app (#175): the sidebar's icon counts them with the
//! person's terminals, the composer bar's "Background Terminals" menu lists them as spawned by
//! the agent and stops them, and the transcript shows the `<terminal-notification>` the agent got
//! as the reference's "Received a terminal update".

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use gpui::{Modifiers, TestAppContext, VisualTestContext};
use serde_json::json;
use trama_app::ThreadView;
use trama_core::ThreadId;
use trama_runtime::{AgentTerminalStatus, TerminalInfo, TerminalSize};

use crate::common::{
    Env, Reply, answer, anthropic, bounds, document, open_thread, shows, tool_use_block, until,
};

/// A turn whose model starts the command in the background and then answers.
fn started_in_background(env: &Env, command: &str) -> ThreadId {
    env.server.reply(Reply::sse(
        anthropic::message_start("msg_1", 12)
            + &tool_use_block(
                0,
                "toolu_1",
                "terminal",
                &json!({ "command": command, "background": true }),
            )
            + &anthropic::message_end("tool_use", 5),
    ));
    env.server.reply(answer("Started it."));
    env.answered("Start the dev server")
}

/// The agent's command of the thread, as the registry has it now.
fn agent_terminal(env: &Env, thread: ThreadId) -> TerminalInfo {
    env.runtime()
        .terminals(thread)
        .into_iter()
        .find(|info| info.agent.is_some())
        .unwrap()
}

fn click(cx: &mut VisualTestContext, selector: String) {
    until(cx, |cx| shows(cx, selector.clone()));
    let at = bounds(cx, selector).center();
    cx.simulate_click(at, Modifiers::none());
}

#[gpui::test]
fn the_sidebar_and_menu_count_and_stop_both_kinds_of_terminal(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = started_in_background(&env, "sleep 600");
    let id = agent_terminal(&env, thread).id;
    let shell = env
        .tokio
        .block_on(env.runtime().open_terminal(
            thread,
            TerminalSize {
                columns: 80,
                rows: 24,
            },
        ))
        .unwrap();
    env.runtime().set_terminal_background(shell.id, true);
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        shows(cx, format!("thread-background-terminals-status-{thread}-2"))
    });
    until(cx, |cx| shows(cx, "background-terminals-button".to_owned()));
    view.update_in(cx, ThreadView::toggle_terminal_menu);

    until(cx, |cx| shows(cx, format!("background-terminal-{id}")));
    assert!(shows(cx, "background-terminal-title-sleep 600".to_owned()));
    assert!(shows(
        cx,
        format!("background-terminal-title-{}", shell.title)
    ));
    assert!(shows(
        cx,
        "background-terminal-origin-Spawned by the agent · On this machine".to_owned()
    ));
    assert!(shows(
        cx,
        "background-terminal-origin-Spawned by you · On this machine".to_owned()
    ));
    assert!(!shows(cx, format!("bring-inline-{id}")));
    // The transcript does not show the agent's command as an inline terminal.
    assert!(!shows(cx, format!("inline-terminal-{id}")));
    assert!(!shows(cx, "highlighted-tool-call-toolu_1".to_owned()));
    click(cx, format!("scroll-to-tool-call-{id}"));
    until(cx, |cx| {
        shows(cx, "highlighted-tool-call-toolu_1".to_owned())
    });

    view.update_in(cx, ThreadView::toggle_terminal_menu);
    click(cx, format!("stop-process-{id}"));

    until(cx, |cx| {
        shows(cx, format!("thread-background-terminals-status-{thread}-1"))
    });
    until(cx, |_| {
        agent_terminal(&env, thread).agent.unwrap().status == AgentTerminalStatus::Stopped
    });
    assert_eq!(env.runtime().background_terminals(thread), 1);

    view.update_in(cx, ThreadView::toggle_terminal_menu);
    click(cx, "stop-all-terminals".to_owned());
    until(cx, |_| env.runtime().background_terminals(thread) == 0);
}

#[gpui::test]
fn the_transcript_shows_the_terminal_update_of_the_turn_it_opened(cx: &mut TestAppContext) {
    let env = Env::new();
    // The command waits for the test, so it ends after the turn that started it.
    let thread = started_in_background(&env, "while [ ! -f go ]; do sleep 0.05; done; echo pronto");
    env.server.reply(answer("It printed pronto."));
    std::fs::write(env.project().join("go"), "").unwrap();
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        let text = document(&view, cx);
        text.contains("Received a terminal update") && text.contains("It printed pronto.")
    });
    let text = document(&view, cx);
    assert!(!text.contains("<terminal-notification"), "{text}");
    click(cx, "fold-1:0".to_owned());
    until(cx, |cx| {
        document(&view, cx).contains(
            "Background terminal exited with code 0: while [ ! -f go ]; do sleep 0.05; done; echo \
             pronto",
        )
    });
}

#[gpui::test]
fn the_open_thread_streams_the_turn_a_notice_opened(cx: &mut TestAppContext) {
    let env = Env::new();
    let thread = started_in_background(&env, "while [ ! -f go ]; do sleep 0.05; done; echo pronto");
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);
    until(cx, |cx| document(&view, cx).contains("Started it."));
    let release = std::sync::Arc::new(tokio::sync::Notify::new());
    env.server.reply(
        Reply::sse(
            anthropic::message_start("msg_2", 12) + &anthropic::text_block(0, &["Saw it end."]),
        )
        .then(crate::common::Piece::Wait(std::sync::Arc::clone(&release)))
        .then(crate::common::Piece::Bytes(
            anthropic::message_end("end_turn", 3).into_bytes(),
        )),
    );

    std::fs::write(env.project().join("go"), "").unwrap();

    until(cx, |cx| {
        crate::common::running(&view, cx) && document(&view, cx).contains("Saw it end.")
    });
    release.notify_one();
    until(cx, |cx| !crate::common::running(&view, cx));
    assert!(document(&view, cx).contains("Received a terminal update"));
}
