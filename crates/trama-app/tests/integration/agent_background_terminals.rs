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
use trama_runtime::{AgentTerminalStatus, TerminalInfo};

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
fn the_sidebar_and_the_composer_bar_count_and_stop_the_agents_background_command(
    cx: &mut TestAppContext,
) {
    let env = Env::new();
    let thread = started_in_background(&env, "sleep 600");
    let id = agent_terminal(&env, thread).id;
    let (window, cx) = env.open(cx);
    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        shows(cx, format!("thread-background-terminals-status-{thread}-1"))
    });
    until(cx, |cx| shows(cx, "background-terminals-button".to_owned()));
    view.update_in(cx, ThreadView::toggle_terminal_menu);

    until(cx, |cx| shows(cx, format!("background-terminal-{id}")));
    assert!(shows(cx, format!("background-terminal-{id}-agent")));
    assert!(!shows(cx, format!("bring-inline-{id}")));
    // The transcript does not show the agent's command as an inline terminal.
    assert!(!shows(cx, format!("inline-terminal-{id}")));
    click(cx, format!("stop-process-{id}"));

    until(cx, |cx| {
        !shows(cx, format!("thread-background-terminals-status-{thread}-1"))
    });
    until(cx, |_| {
        agent_terminal(&env, thread).agent.unwrap().status == AgentTerminalStatus::Stopped
    });
    assert_eq!(env.runtime().background_terminals(thread), 0);
}

#[gpui::test]
fn the_transcript_shows_the_terminal_update_the_agent_received(cx: &mut TestAppContext) {
    let env = Env::new();
    // The command waits for the test, so it ends after the turn that started it.
    let thread = started_in_background(&env, "while [ ! -f go ]; do sleep 0.05; done; echo pronto");
    std::fs::write(env.project().join("go"), "").unwrap();
    env.tokio.block_on(async {
        tokio::time::timeout(crate::common::PATIENCE, async {
            while agent_terminal(&env, thread).agent.unwrap().status == AgentTerminalStatus::Running
            {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("the background command did not end in time");
    });
    env.server.reply(answer("It printed pronto."));
    env.prompt(thread, "Did it finish?");
    let (window, cx) = env.open(cx);

    let view = open_thread(&window, thread, cx);

    until(cx, |cx| {
        document(&view, cx).contains("Received a terminal update")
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
