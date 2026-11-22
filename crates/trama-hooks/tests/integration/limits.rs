//! O limite dos textos de um hook pela API do motor (§4.2 de
//! `docs/research/m4b-claude-code-hooks.md`): o `additionalContext`, o `systemMessage` e o stdout
//! em texto puro têm até 10.000 caracteres cada; acima disso, o texto vai para um arquivo da
//! sessão, e no lugar dele fica o caminho com uma prévia.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use std::path::PathBuf;

use common::{Answer, Bench, block, command, firing, read};
use serde_json::json;
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Outcome, PREVIEW, TEXT_LIMIT};

/// Um texto de `length` caracteres, com acento, que muda a cada posição.
fn long(length: usize) -> String {
    "áé0123456789".chars().cycle().take(length).collect()
}

/// O caminho que o texto no lugar do grande demais aponta.
fn saved_path(shown: &str) -> PathBuf {
    let after = shown.split("Full output saved to: ").nth(1).unwrap();
    PathBuf::from(after.lines().next().unwrap())
}

async fn answered(bench: &Bench, event: HookEvent, answer: &Answer, outputs: bool) -> Outcome {
    let script = bench.script(answer);
    let mut session = bench.session();
    if outputs {
        session.outputs = Some(bench.path("sessão"));
    }
    bench
        .fire_in(
            &session,
            &block(event, None, &[command(&script)]),
            &firing(event, None),
        )
        .await
}

#[tokio::test]
async fn a_context_up_to_the_limit_comes_whole() {
    let bench = Bench::new();
    let text = long(TEXT_LIMIT);
    let answer = Answer::json(&json!({ "hookSpecificOutput": { "additionalContext": text } }));

    let outcome = answered(&bench, HookEvent::UserPromptSubmit, &answer, true).await;

    assert_eq!(outcome.context, [text]);
    assert!(!bench.path("sessão").exists());
}

#[tokio::test]
async fn a_context_over_the_limit_goes_to_a_file_and_the_model_gets_the_path_with_a_preview() {
    let bench = Bench::new();
    let text = long(TEXT_LIMIT + 1);
    let answer = Answer::json(&json!({ "hookSpecificOutput": { "additionalContext": text } }));

    let outcome = answered(&bench, HookEvent::UserPromptSubmit, &answer, true).await;

    let shown = &outcome.context[0];
    let path = saved_path(shown);
    assert!(path.starts_with(bench.path("sessão")), "{path:?}");
    assert_eq!(read(&path), text);
    let preview: String = text.chars().take(PREVIEW).collect();
    assert_eq!(
        *shown,
        format!(
            "Hook output too large (10001 characters). Full output saved to: {}\n\nPreview (first \
             2000 characters):\n{preview}",
            path.display()
        )
    );
    assert_eq!(outcome.notices[0].text, *shown);
}

#[tokio::test]
async fn a_system_message_and_plain_text_over_the_limit_are_measured_one_by_one() {
    let bench = Bench::new();
    let message = long(TEXT_LIMIT + 5);
    let message_answer = Answer::json(&json!({
        "systemMessage": message,
        "hookSpecificOutput": { "additionalContext": "curto" },
    }));
    let plain = long(TEXT_LIMIT * 2);

    let warned = answered(&bench, HookEvent::UserPromptSubmit, &message_answer, true).await;
    let printed = answered(
        &bench,
        HookEvent::SessionStart,
        &Answer::code(0).stdout(&plain),
        true,
    )
    .await;

    assert_eq!(warned.notices[0].kind, HookNoticeKind::Message);
    assert_eq!(read(&saved_path(&warned.notices[0].text)), message);
    assert_eq!(warned.context, ["curto"]);
    assert_eq!(read(&saved_path(&printed.context[0])), plain);
    assert_ne!(
        saved_path(&warned.notices[0].text),
        saved_path(&printed.context[0])
    );
}

#[tokio::test]
async fn without_a_session_folder_the_text_is_cut_at_the_limit() {
    let bench = Bench::new();
    let text = long(TEXT_LIMIT + 3);

    let outcome = answered(
        &bench,
        HookEvent::UserPromptSubmit,
        &Answer::code(0).stdout(&text),
        false,
    )
    .await;

    let kept: String = text.chars().take(TEXT_LIMIT).collect();
    assert_eq!(
        outcome.context,
        [format!("{kept}\n[truncated: 10003 characters]")]
    );
}

#[tokio::test]
async fn the_plain_text_of_a_pre_compact_is_cut_at_the_limit_and_not_saved() {
    let bench = Bench::new();
    let text = long(TEXT_LIMIT + 1);

    let outcome = answered(
        &bench,
        HookEvent::PreCompact,
        &Answer::code(0).stdout(&text),
        true,
    )
    .await;

    let kept: String = text.chars().take(TEXT_LIMIT).collect();
    assert_eq!(
        outcome.compact_instructions,
        [format!("{kept}\n[truncated: 10001 characters]")]
    );
    assert!(!bench.path("sessão").exists());
}
