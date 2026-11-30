//! The Ask mode of the command palette (#178): a question about Trama goes to the auxiliary
//! model, the one of the thread title, with the commands the app has, and the answer comes back
//! as a few sentences and the ids of the commands that do what the person asked.

// Assertions and fixture setup fail the test right away.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use trama_core::Purpose;
use trama_runtime::{ModelSpec, PaletteAnswer, PaletteCommand, RuntimeError};

fn reply(text: &str) -> Reply {
    Reply::sse(message_start("msg_a", 900) + &text_block(0, &[text]) + &message_end("end_turn", 40))
}

fn commands() -> Vec<PaletteCommand> {
    vec![
        PaletteCommand {
            id: "trama_app::NewThread".to_owned(),
            label: "New Thread".to_owned(),
            keybinding: Some("⌘N".to_owned()),
        },
        PaletteCommand {
            id: "trama_app::ToggleSidebar".to_owned(),
            label: "Toggle Sidebar".to_owned(),
            keybinding: None,
        },
    ]
}

#[tokio::test(flavor = "multi_thread")]
async fn the_question_and_answer_use_the_instances_redaction_rules() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    std::fs::write(
        env.runtime.instance().settings(),
        serde_json::json!({
            "redaction": { "patterns": [{"type": "demo", "regex": "DEMO_[0-9]{4}"}] }
        })
        .to_string(),
    )
    .unwrap();
    server.reply(reply("To continue, use DEMO_4321.\nCOMMANDS: NONE"));

    let answer = env
        .runtime
        .ask_palette(None, None, "What is DEMO_1234?", &commands())
        .await
        .unwrap();
    assert_eq!(answer.text, "To continue, use [redacted:demo].");
    let request = server.requests().last().unwrap().json();
    assert_eq!(
        request["messages"][0]["content"][0]["text"],
        "What is [redacted:demo]?"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_answered_by_the_model_of_the_open_thread_with_the_commands_it_names() {
    let server = TestServer::start().await;
    server.reply(reply("Done."));
    let env = Env::new(&server).await;
    let handle = env.start("Fix the parser").await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_turn_summaries().await;
    server.reply(reply(
        "Press ⌘N to start a new thread in the current project.\n\
         COMMANDS: trama_app::NewThread, editor::Unknown",
    ));

    let answer = env
        .runtime
        .ask_palette(Some(thread), None, "How do I start over?", &commands())
        .await
        .unwrap();

    assert_eq!(
        answer,
        PaletteAnswer {
            text: "Press ⌘N to start a new thread in the current project.".to_owned(),
            commands: vec!["trama_app::NewThread".to_owned()],
        }
    );
    let request = server.requests().last().unwrap().json();
    assert_eq!(request["model"], "claude-opus-5-5");
    let system = request["system"].as_str().unwrap();
    assert!(
        system.contains("The user asked a question from Trama's command palette."),
        "{system}"
    );
    assert!(
        system.contains("- trama_app::NewThread: New Thread, keybinding: ⌘N\n"),
        "{system}"
    );
    assert!(
        system.contains("- trama_app::ToggleSidebar: Toggle Sidebar\n"),
        "{system}"
    );
    assert!(system.contains("Workspace"), "the introduction: {system}");
    assert_eq!(
        request["messages"][0]["content"][0]["text"],
        "How do I start over?"
    );
    let usage = env.other_connection().request_usage(thread).unwrap();
    let asked: Vec<_> = usage
        .iter()
        .filter(|record| record.purpose == Purpose::PaletteAsk)
        .collect();
    assert_eq!(asked.len(), 1, "{usage:?}");
    assert_eq!(asked[0].model, "claude-opus-5-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_is_answered_by_the_model_chosen_in_the_composer_and_not_the_last_turns() {
    let server = TestServer::start().await;
    server.reply(reply("Done."));
    let env = Env::new(&server).await;
    server.always(
        "GET",
        "/v1/models",
        common::anthropic::listing(vec![
            common::anthropic::listed("claude-opus-5-5", 32_000),
            common::anthropic::listed("claude-haiku-4-5", 32_000),
        ]),
    );
    let handle = env.start("Fix the parser").await;
    let thread = handle.thread();
    finish(handle).await;
    env.runtime.wait_turn_summaries().await;
    server.reply(reply("Press ⌘N.\nCOMMANDS: trama_app::NewThread"));

    // The composer chose another model for the next turn (L88), as the reference's
    // `ThreadView::selected_model`.
    let chosen = ModelSpec::new("anthropic", "claude-haiku-4-5");
    env.runtime
        .ask_palette(
            Some(thread),
            Some(&chosen),
            "How do I start over?",
            &commands(),
        )
        .await
        .unwrap();

    let request = server.requests().last().unwrap().json();
    assert_eq!(request["model"], "claude-haiku-4-5");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_without_an_open_thread_uses_the_default_model_and_may_name_no_command() {
    let server = TestServer::start().await;
    server.reply(reply(
        "Trama keeps each thread in its own checkout.\nCOMMANDS: NONE",
    ));
    let env = Env::new(&server).await;

    let answer = env
        .runtime
        .ask_palette(None, None, "What is a checkout?", &commands())
        .await
        .unwrap();

    assert_eq!(answer.text, "Trama keeps each thread in its own checkout.");
    assert!(answer.commands.is_empty());
    assert_eq!(
        server.requests().last().unwrap().json()["model"],
        "claude-opus-5-5"
    );
    let daily = env.other_connection().daily_usage().unwrap();
    assert!(
        daily
            .iter()
            .any(|day| day.purpose == Purpose::PaletteAsk && day.request_count == 1),
        "{daily:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_reply_cut_by_the_output_limit_is_refused() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_a", 900)
            + &text_block(0, &["Press ⌘N to"])
            + &message_end("max_tokens", 400),
    ));
    let env = Env::new(&server).await;

    let refused = env
        .runtime
        .ask_palette(None, None, "How do I start over?", &commands())
        .await;

    assert!(
        matches!(refused, Err(RuntimeError::PaletteNotAnswered { .. })),
        "{refused:?}"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_question_without_any_model_says_so() {
    let env = Env::without_provider(|options| options).await;

    let refused = env
        .runtime
        .ask_palette(None, None, "How do I start over?", &commands())
        .await;

    let Err(RuntimeError::PaletteNotAnswered { reason }) = refused else {
        panic!("{refused:?}");
    };
    assert!(reason.contains("No model is available"), "{reason}");
}
