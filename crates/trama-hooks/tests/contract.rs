//! A tabela do contrato dos hooks do Claude Code pela API do motor (I17 do grill do M4b;
//! `docs/research/m4b-claude-code-hooks.md` §1.2, §3 e §4): o código de saída, o stdout e o evento
//! decidem juntos, os campos universais têm o efeito documentado, vários hooks rodam até o fim
//! com a decisão mais forte vencendo, e uma falha deixa a ação seguir, salvo `onFailure: "block"`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod common;

use std::time::{Duration, Instant};

use common::{Answer, Bench, block, command, command_with, firing, notices, tool};
use serde_json::{Value, json};
use trama_core::{HookEvent, HookNoticeKind};
use trama_hooks::{Decision, Outcome, Refusal, parse};

#[allow(
    clippy::unnecessary_wraps,
    reason = "Compara com o `refusal` do resultado, que é um `Option`."
)]
fn deny(reason: &str) -> Option<Refusal> {
    Some(Refusal {
        decision: Decision::Deny,
        reason: reason.to_owned(),
    })
}

fn bash(command: &str) -> trama_hooks::Firing {
    tool(
        HookEvent::PreToolUse,
        "Bash",
        &json!({ "command": command }),
    )
}

/// O disparo de um evento com um hook só, que responde assim.
async fn one(bench: &Bench, event: HookEvent, answer: &Answer) -> Outcome {
    let script = bench.script(answer);
    bench
        .fire(
            &block(event, None, &[command(&script)]),
            &firing(event, None),
        )
        .await
}

fn context(text: &str) -> Value {
    json!({ "hookSpecificOutput": { "additionalContext": text } })
}

#[tokio::test]
async fn exit_zero_applies_a_single_object_with_only_spaces_around() {
    let bench = Bench::new();
    let answer = Answer::code(0).stdout(&format!("  \n{}\n\n", context("lembre dos testes")));

    let outcome = one(&bench, HookEvent::UserPromptSubmit, &answer).await;

    assert_eq!(outcome.context, ["lembre dos testes"]);
    assert_eq!(outcome.refusal, None);
}

#[tokio::test]
async fn an_array_a_json_text_or_plain_text_is_plain_text() {
    let bench = Bench::new();

    for stdout in ["[1, 2]", "\"oi\"", "texto puro"] {
        let outcome = one(
            &bench,
            HookEvent::UserPromptSubmit,
            &Answer::code(0).stdout(stdout),
        )
        .await;
        assert_eq!(outcome.context, [stdout], "{stdout}");
    }
}

#[tokio::test]
async fn plain_text_reaches_the_model_only_in_the_events_that_read_it() {
    let bench = Bench::new();
    let answer = Answer::code(0).stdout("contexto em texto");

    for event in [
        HookEvent::UserPromptSubmit,
        HookEvent::UserPromptExpansion,
        HookEvent::SessionStart,
        HookEvent::PostModelSwitch,
    ] {
        assert_eq!(
            one(&bench, event, &answer).await.context,
            ["contexto em texto"],
            "{event}"
        );
    }
    for event in [
        HookEvent::PreToolUse,
        HookEvent::Stop,
        HookEvent::Notification,
    ] {
        let outcome = one(&bench, event, &answer).await;
        assert_eq!(outcome, Outcome::default(), "{event}");
    }
}

#[tokio::test]
async fn plain_text_of_a_pre_compact_becomes_an_instruction_for_the_summary() {
    let bench = Bench::new();

    let outcome = one(
        &bench,
        HookEvent::PreCompact,
        &Answer::code(0).stdout("guarde as decisões"),
    )
    .await;

    assert_eq!(outcome.compact_instructions, ["guarde as decisões"]);
    assert!(outcome.context.is_empty());
}

#[tokio::test]
async fn two_json_lines_or_a_broken_object_are_a_failure_that_lets_the_action_go() {
    let bench = Bench::new();

    for stdout in ["{\"continue\": false}\n{\"decision\": \"block\"}", "{nada}"] {
        let outcome = one(&bench, HookEvent::Stop, &Answer::code(0).stdout(stdout)).await;

        assert_eq!(outcome.refusal, None, "{stdout}");
        assert_eq!(outcome.halt, None, "{stdout}");
        let kinds: Vec<HookNoticeKind> = notices(&outcome)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        assert_eq!(kinds, [HookNoticeKind::Failed], "{stdout}");
        assert!(
            outcome.notices[0].text.contains("não é um JSON válido"),
            "{stdout}"
        );
    }
}

#[tokio::test]
async fn a_field_of_the_wrong_type_fails_the_schema_and_nothing_applies() {
    let bench = Bench::new();
    let answer = Answer::json(&json!({
        "continue": "não",
        "hookSpecificOutput": { "additionalContext": "x" },
    }));

    let outcome = one(&bench, HookEvent::UserPromptSubmit, &answer).await;

    assert!(outcome.context.is_empty());
    assert_eq!(outcome.halt, None);
    assert_eq!(
        notices(&outcome),
        [(
            HookNoticeKind::Failed,
            "a saída não segue o schema do Claude Code: `continue` precisa ser bool".to_owned()
        )]
    );
}

#[tokio::test]
async fn exit_two_blocks_the_events_that_block_with_the_stderr_as_the_reason() {
    let bench = Bench::new();
    let answer = Answer::code(2).stderr("  não pode  \n");

    for event in [
        HookEvent::PreToolUse,
        HookEvent::UserPromptSubmit,
        HookEvent::UserPromptExpansion,
        HookEvent::Stop,
        HookEvent::SubagentStop,
        HookEvent::TeammateIdle,
        HookEvent::TaskCreated,
        HookEvent::TaskCompleted,
        HookEvent::ConfigChange,
        HookEvent::PostToolBatch,
        HookEvent::PreCompact,
        HookEvent::PreModelSwitch,
        HookEvent::Elicitation,
        HookEvent::ElicitationResult,
        HookEvent::WorktreeCreate,
        HookEvent::WorktreeRemove,
    ] {
        let outcome = one(&bench, event, &answer).await;
        assert_eq!(outcome.refusal, deny("não pode"), "{event}");
        assert!(outcome.context.is_empty(), "{event}");
    }
}

#[tokio::test]
async fn exit_two_after_the_tool_shows_the_stderr_to_the_model() {
    let bench = Bench::new();

    for event in [HookEvent::PostToolUse, HookEvent::PostToolUseFailure] {
        let outcome = one(&bench, event, &Answer::code(2).stderr("o lint falhou")).await;
        assert_eq!(outcome.refusal, None, "{event}");
        assert_eq!(outcome.context, ["o lint falhou"], "{event}");
    }
}

#[tokio::test]
async fn exit_two_in_the_events_that_only_watch_shows_the_stderr_to_the_person() {
    let bench = Bench::new();
    let script = bench.script(&Answer::code(2).stderr("aviso do hook"));
    // O timeout folgado alarga o orçamento de 1,5 s do SessionEnd numa máquina carregada.
    let handler = command_with(&script, &json!({ "timeout": 30 }));

    for event in [
        HookEvent::SessionStart,
        HookEvent::SessionEnd,
        HookEvent::SubagentStart,
        HookEvent::PostCompact,
        HookEvent::PostModelSwitch,
        HookEvent::CwdChanged,
        HookEvent::FileChanged,
    ] {
        let outcome = bench
            .fire(
                &block(event, None, std::slice::from_ref(&handler)),
                &firing(event, None),
            )
            .await;
        assert_eq!(outcome.refusal, None, "{event}");
        assert!(outcome.context.is_empty(), "{event}");
        assert_eq!(
            notices(&outcome),
            [(HookNoticeKind::Message, "aviso do hook".to_owned())],
            "{event}"
        );
    }
}

#[tokio::test]
async fn exit_two_is_ignored_where_the_claude_code_ignores_it() {
    let bench = Bench::new();
    let answer = Answer::code(2).stderr("ignorado");

    for event in [
        HookEvent::StopFailure,
        HookEvent::Notification,
        HookEvent::InstructionsLoaded,
        HookEvent::PermissionRequest,
        HookEvent::PermissionDenied,
        HookEvent::Setup,
        HookEvent::DirectoryAdded,
        HookEvent::MessageDisplay,
    ] {
        assert_eq!(
            one(&bench, event, &answer).await,
            Outcome::default(),
            "{event}"
        );
    }
}

#[tokio::test]
async fn exit_two_reads_the_json_too_but_an_allow_does_not_undo_the_block() {
    let bench = Bench::new();
    let allows = bench.script(
        &Answer::code(2).stderr("pelo stderr").stdout(
            &json!({ "hookSpecificOutput": {
                "permissionDecision": "allow",
                "additionalContext": "lido",
            } })
            .to_string(),
        ),
    );

    let outcome = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command(&allows)]),
            &bash("ls"),
        )
        .await;

    assert_eq!(outcome.refusal, deny("pelo stderr"));
    assert_eq!(outcome.context, ["lido"]);
}

#[tokio::test]
async fn exit_two_with_a_json_that_also_blocks_takes_the_reason_of_the_json() {
    let bench = Bench::new();
    let denies = bench.script(
        &Answer::code(2).stderr("pelo stderr").stdout(
            &json!({ "hookSpecificOutput": {
                "permissionDecision": "deny",
                "permissionDecisionReason": "pelo JSON",
            } })
            .to_string(),
        ),
    );
    let stops = bench.script(
        &Answer::code(2)
            .stderr("pelo stderr")
            .stdout(&json!({ "decision": "block", "reason": "pelo JSON" }).to_string()),
    );

    let tool = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command(&denies)]),
            &bash("ls"),
        )
        .await;
    let stop = bench
        .fire(
            &block(HookEvent::Stop, None, &[command(&stops)]),
            &firing(HookEvent::Stop, None),
        )
        .await;

    assert_eq!(tool.refusal, deny("pelo JSON"));
    assert_eq!(stop.refusal, deny("pelo JSON"));
}

#[tokio::test]
async fn another_code_with_a_valid_json_lets_the_json_decide() {
    let bench = Bench::new();
    let answer = Answer::code(1).stdout(
        &json!({ "hookSpecificOutput": {
            "permissionDecision": "deny",
            "permissionDecisionReason": "o JSON decide",
        } })
        .to_string(),
    );
    let script = bench.script(&answer);

    let outcome = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command(&script)]),
            &bash("ls"),
        )
        .await;

    assert_eq!(outcome.refusal, deny("o JSON decide"));
}

#[tokio::test]
async fn another_code_without_json_fails_and_the_action_goes() {
    let bench = Bench::new();

    let outcome = one(
        &bench,
        HookEvent::UserPromptSubmit,
        &Answer::code(1).stderr("quebrou").stdout("texto"),
    )
    .await;

    assert_eq!(outcome.refusal, None);
    assert!(outcome.context.is_empty());
    assert_eq!(
        notices(&outcome),
        [(
            HookNoticeKind::Failed,
            "saiu com o código 1: quebrou".to_owned()
        )]
    );
}

#[tokio::test]
async fn a_hook_that_does_not_start_fails_and_the_action_goes() {
    let bench = Bench::new();
    let missing = json!({ "type": "command", "command": "/não/existe", "args": [] });

    let outcome = bench
        .fire(&block(HookEvent::PreToolUse, None, &[missing]), &bash("ls"))
        .await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(outcome.notices[0].kind, HookNoticeKind::Failed);
    assert!(
        outcome.notices[0].text.starts_with("não começou"),
        "{:?}",
        outcome.notices
    );
}

#[tokio::test]
async fn in_the_worktree_events_any_code_but_zero_fails_the_action() {
    let bench = Bench::new();

    for event in [HookEvent::WorktreeCreate, HookEvent::WorktreeRemove] {
        let outcome = one(&bench, event, &Answer::code(1).stderr("sem git")).await;
        assert_eq!(
            outcome.refusal,
            deny("saiu com o código 1: sem git"),
            "{event}"
        );
    }
}

#[tokio::test]
async fn continue_false_stops_the_agent_with_the_stop_reason_but_does_not_deny_the_tool() {
    let bench = Bench::new();
    let script = bench.script(&Answer::json(&json!({
        "continue": false,
        "stopReason": "chega por hoje",
    })));

    let outcome = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command(&script)]),
            &bash("ls"),
        )
        .await;

    assert_eq!(outcome.halt.as_deref(), Some("chega por hoje"));
    assert_eq!(outcome.refusal, None);
    assert_eq!(
        notices(&outcome),
        [(HookNoticeKind::Stopped, "chega por hoje".to_owned())]
    );
}

#[tokio::test]
async fn in_a_stop_continue_false_beats_the_block_of_another_hook() {
    let bench = Bench::new();
    let blocks = bench.script(&Answer::code(2).stderr("rode os testes"));
    let halts = bench.script(&Answer::json(&json!({ "continue": false })));

    let outcome = bench
        .fire(
            &block(HookEvent::Stop, None, &[command(&blocks), command(&halts)]),
            &firing(HookEvent::Stop, None),
        )
        .await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(outcome.halt.as_deref(), Some(""));
}

#[tokio::test]
async fn the_events_that_discard_continue_and_system_message_discard_them() {
    let bench = Bench::new();
    let script = bench.script(&Answer::json(
        &json!({ "continue": false, "systemMessage": "oi" }),
    ));
    // O timeout folgado alarga o orçamento de 1,5 s do SessionEnd numa máquina carregada.
    let handler = command_with(&script, &json!({ "timeout": 30 }));

    for event in [
        HookEvent::Notification,
        HookEvent::ConfigChange,
        HookEvent::PreCompact,
        HookEvent::PostCompact,
        HookEvent::Elicitation,
        HookEvent::MessageDisplay,
        HookEvent::SessionEnd,
        HookEvent::StopFailure,
    ] {
        let outcome = bench
            .fire(
                &block(event, None, std::slice::from_ref(&handler)),
                &firing(event, None),
            )
            .await;
        assert_eq!(outcome, Outcome::default(), "{event}");
    }
}

#[tokio::test]
async fn system_message_warns_the_person_and_suppress_output_changes_nothing() {
    let bench = Bench::new();
    let answer = Answer::json(&json!({
        "systemMessage": "cuidado com o deploy",
        "suppressOutput": true,
        "hookSpecificOutput": { "hookEventName": "UserPromptSubmit", "additionalContext": "ctx" },
    }));

    let outcome = one(&bench, HookEvent::UserPromptSubmit, &answer).await;

    assert_eq!(outcome.context, ["ctx"]);
    assert_eq!(
        notices(&outcome),
        [
            (HookNoticeKind::Message, "cuidado com o deploy".to_owned()),
            (HookNoticeKind::Context, "ctx".to_owned()),
        ]
    );
}

#[tokio::test]
async fn a_hook_specific_output_of_another_event_is_ignored() {
    let bench = Bench::new();
    let answer = Answer::json(&json!({
        "hookSpecificOutput": { "hookEventName": "SessionStart", "additionalContext": "errado" },
    }));

    let outcome = one(&bench, HookEvent::UserPromptSubmit, &answer).await;

    assert_eq!(outcome, Outcome::default());
}

#[tokio::test]
async fn the_hook_specific_output_of_each_hook_comes_for_the_fields_of_the_event() {
    let bench = Bench::new();
    let first = bench.script(&Answer::json(&json!({
        "hookSpecificOutput": { "hookEventName": "SessionStart", "sessionTitle": "Deploy" },
    })));
    let second = bench.script(&Answer::json(&json!({
        "hookSpecificOutput": { "watchPaths": ["/tmp/x"] },
    })));

    let outcome = bench
        .fire(
            &block(
                HookEvent::SessionStart,
                None,
                &[command(&first), command(&second)],
            ),
            &firing(HookEvent::SessionStart, Some("startup")),
        )
        .await;

    assert_eq!(
        outcome.specific,
        [
            json!({ "hookEventName": "SessionStart", "sessionTitle": "Deploy" })
                .as_object()
                .unwrap()
                .clone(),
            json!({ "watchPaths": ["/tmp/x"] })
                .as_object()
                .unwrap()
                .clone(),
        ]
    );
}

#[tokio::test]
async fn the_top_decision_blocks_the_events_that_read_it() {
    let bench = Bench::new();
    let answer = Answer::json(&json!({ "decision": "block", "reason": "ainda não" }));

    for event in [
        HookEvent::UserPromptSubmit,
        HookEvent::Stop,
        HookEvent::PostToolBatch,
        HookEvent::ConfigChange,
        HookEvent::PreCompact,
        HookEvent::PreModelSwitch,
    ] {
        assert_eq!(
            one(&bench, event, &answer).await.refusal,
            deny("ainda não"),
            "{event}"
        );
    }
    let after = one(&bench, HookEvent::PostToolUse, &answer).await;
    assert_eq!(after.refusal, None);
    assert_eq!(after.context, ["ainda não"]);
}

#[tokio::test]
async fn the_model_switch_reads_deny_and_ask_but_not_defer() {
    let bench = Bench::new();
    let decided = |decision: &str| {
        Answer::json(&json!({ "hookSpecificOutput": {
            "permissionDecision": decision,
            "permissionDecisionReason": "custo",
        } }))
    };

    let denied = one(&bench, HookEvent::PreModelSwitch, &decided("deny")).await;
    let asked = one(&bench, HookEvent::PreModelSwitch, &decided("ask")).await;
    let deferred = one(&bench, HookEvent::PreModelSwitch, &decided("defer")).await;

    assert_eq!(denied.refusal, deny("custo"));
    assert_eq!(
        asked.refusal,
        Some(Refusal {
            decision: Decision::Ask,
            reason: "custo".to_owned()
        })
    );
    assert_eq!(deferred.refusal, None);
}

#[tokio::test]
async fn every_hook_runs_to_the_end_deny_wins_then_defer_ask_and_allow_and_every_context_comes() {
    let bench = Bench::new();
    let decided = |decision: &str| {
        Answer::json(&json!({ "hookSpecificOutput": {
            "permissionDecision": decision,
            "permissionDecisionReason": decision,
            "additionalContext": format!("contexto de {decision}"),
        } }))
    };
    let allow = bench.script(&decided("allow"));
    let ask = bench.script(&decided("ask"));
    let deny_slowly = bench.script(&decided("deny").sleep(0.3));
    let defer = bench.script(&decided("defer"));
    let slow_side_effect = bench.script(&Answer::code(0).sleep(0.5));

    let outcome = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                Some("Bash"),
                &[
                    command(&allow),
                    command(&ask),
                    command(&deny_slowly),
                    command(&defer),
                    command(&slow_side_effect),
                ],
            ),
            &bash("ls"),
        )
        .await;

    assert_eq!(outcome.refusal, deny("deny"));
    assert_eq!(
        outcome.context,
        [
            "contexto de allow",
            "contexto de ask",
            "contexto de deny",
            "contexto de defer"
        ]
    );
    assert!(
        bench.received(4).is_some(),
        "o hook lento não rodou até o fim"
    );

    let without_deny = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                None,
                &[command(&ask), command(&defer), command(&allow)],
            ),
            &bash("ls"),
        )
        .await;
    assert_eq!(
        without_deny.refusal,
        Some(Refusal {
            decision: Decision::Defer,
            reason: "defer".to_owned()
        })
    );
}

#[tokio::test]
async fn the_reasons_of_the_hooks_that_refuse_alike_come_one_per_line() {
    let bench = Bench::new();
    let first = bench.script(&Answer::code(2).stderr("primeiro"));
    let second = bench.script(&Answer::code(2).stderr("segundo"));

    let outcome = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                None,
                &[command(&first), command(&second)],
            ),
            &bash("ls"),
        )
        .await;

    assert_eq!(outcome.refusal, deny("primeiro\nsegundo"));
}

#[tokio::test]
async fn with_on_failure_block_a_failure_is_the_exit_two_of_the_event() {
    let bench = Bench::new();
    let fails = bench.script(&Answer::code(1).stderr("sem rede"));
    let fails_with_allow =
        bench.script(&Answer::code(3).stdout(
            &json!({ "hookSpecificOutput": { "permissionDecision": "allow" } }).to_string(),
        ));
    let blocking = json!({ "onFailure": "block" });

    let denied = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                None,
                &[
                    command_with(&fails, &blocking),
                    command_with(&fails_with_allow, &blocking),
                ],
            ),
            &bash("ls"),
        )
        .await;
    let continued = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command(&fails)]),
            &bash("ls"),
        )
        .await;
    let after = bench
        .fire(
            &block(
                HookEvent::PostToolUse,
                None,
                &[command_with(&fails, &blocking)],
            ),
            &tool(HookEvent::PostToolUse, "Bash", &json!({})),
        )
        .await;

    assert_eq!(
        denied.refusal,
        deny("saiu com o código 1: sem rede\nsaiu com o código 3")
    );
    assert_eq!(continued.refusal, None);
    assert_eq!(after.context, ["saiu com o código 1: sem rede"]);
}

#[tokio::test]
async fn on_failure_block_does_not_hold_the_agent_in_the_stop_events() {
    let bench = Bench::new();
    let fails = bench.script(&Answer::code(1));

    for event in [
        HookEvent::Stop,
        HookEvent::SubagentStop,
        HookEvent::TaskCompleted,
        HookEvent::TeammateIdle,
    ] {
        let outcome = bench
            .fire(
                &block(
                    event,
                    None,
                    &[command_with(&fails, &json!({ "onFailure": "block" }))],
                ),
                &firing(event, None),
            )
            .await;
        assert_eq!(outcome.refusal, None, "{event}");
        assert_eq!(outcome.notices[0].kind, HookNoticeKind::Failed, "{event}");
    }
}

#[tokio::test]
async fn a_timeout_kills_the_hook_and_lets_the_action_go_unless_the_failure_blocks() {
    let bench = Bench::new();
    let stuck = bench.script(&Answer::code(2).stderr("tarde demais").sleep(30.0));
    let quick = json!({ "timeout": 0.3 });
    let started = Instant::now();

    let continued = bench
        .fire(
            &block(HookEvent::PreToolUse, None, &[command_with(&stuck, &quick)]),
            &bash("ls"),
        )
        .await;
    let blocked = bench
        .fire(
            &block(
                HookEvent::PreToolUse,
                None,
                &[command_with(
                    &stuck,
                    &json!({ "timeout": 0.3, "onFailure": "block" }),
                )],
            ),
            &bash("ls"),
        )
        .await;

    assert!(
        started.elapsed() < Duration::from_secs(10),
        "{:?}",
        started.elapsed()
    );
    assert_eq!(continued.refusal, None);
    assert_eq!(
        notices(&continued),
        [(
            HookNoticeKind::Failed,
            "passou de 0.3 s e foi morto".to_owned()
        )]
    );
    assert_eq!(blocked.refusal, deny("passou de 0.3 s e foi morto"));
}

#[tokio::test]
async fn a_timeout_blocks_the_model_switch_even_without_on_failure() {
    let bench = Bench::new();
    let stuck = bench.script(&Answer::code(0).sleep(30.0));

    let outcome = bench
        .fire(
            &block(
                HookEvent::PreModelSwitch,
                None,
                &[command_with(&stuck, &json!({ "timeout": 0.2 }))],
            ),
            &firing(HookEvent::PreModelSwitch, Some("claude-opus-5-5")),
        )
        .await;

    assert_eq!(outcome.refusal, deny("passou de 0.2 s e foi morto"));
}

#[tokio::test]
async fn the_hooks_of_a_session_end_share_a_budget_of_a_second_and_a_half() {
    let bench = Bench::new();
    // Dois scripts diferentes: o mesmo hook duas vezes rodaria uma vez só (I47).
    let slow = bench.script(&Answer::code(0).sleep(30.0));
    let other = bench.script(&Answer::code(0).sleep(30.0));
    let started = Instant::now();

    let outcome = bench
        .fire(
            &block(
                HookEvent::SessionEnd,
                None,
                &[command(&slow), command(&other)],
            ),
            &firing(HookEvent::SessionEnd, Some("other")),
        )
        .await;

    let elapsed = started.elapsed();
    assert!(elapsed >= Duration::from_millis(1400), "{elapsed:?}");
    assert!(elapsed < Duration::from_secs(10), "{elapsed:?}");
    assert_eq!(
        notices(&outcome),
        [
            (
                HookNoticeKind::Failed,
                "passou de 1.5 s e foi morto".to_owned()
            ),
            (
                HookNoticeKind::Failed,
                "passou de 1.5 s e foi morto".to_owned()
            ),
        ]
    );
}

#[tokio::test]
async fn a_longer_timeout_raises_the_budget_of_the_session_end_up_to_a_minute() {
    let bench = Bench::new();
    let takes_two = bench.script(&Answer::code(2).stderr("terminou").sleep(2.0));
    let quick = bench.script(&Answer::code(0));

    let outcome = bench
        .fire(
            &block(
                HookEvent::SessionEnd,
                None,
                &[
                    command(&takes_two),
                    command_with(&quick, &json!({ "timeout": 20 })),
                ],
            ),
            &firing(HookEvent::SessionEnd, None),
        )
        .await;

    assert_eq!(
        notices(&outcome),
        [(HookNoticeKind::Message, "terminou".to_owned())]
    );
}

#[test]
fn the_default_timeouts_follow_the_type_and_the_event() {
    let parsed = parse(&json!({
        "PreToolUse": [{ "hooks": [
            { "type": "command", "command": "x" },
            { "type": "http", "url": "http://x" },
            { "type": "prompt", "prompt": "ok?" },
            { "type": "agent", "prompt": "ok?" },
            { "type": "command", "command": "x", "timeout": 5 },
            { "type": "command", "command": "x", "async": true, "timeout": 5 },
            { "type": "command", "command": "x", "asyncRewake": true },
        ] }],
        "UserPromptSubmit": [{ "hooks": [{ "type": "mcp_tool", "server": "s", "tool": "t" }] }],
        "PreModelSwitch": [{ "hooks": [{ "type": "command", "command": "x" }] }],
        "PostModelSwitch": [{ "hooks": [{ "type": "command", "command": "x" }] }],
        "MessageDisplay": [{ "hooks": [{ "type": "command", "command": "x" }, { "type": "prompt", "prompt": "?" }] }],
        "SessionEnd": [{ "hooks": [{ "type": "command", "command": "x" }] }],
    }));

    let seconds: Vec<Option<f64>> = parsed
        .hooks
        .iter()
        .map(|hook| hook.timeout().map(|timeout| timeout.as_secs_f64()))
        .collect();

    assert_eq!(
        seconds,
        [
            Some(600.0),
            Some(600.0),
            Some(30.0),
            Some(60.0),
            Some(5.0),
            None,
            Some(600.0),
            Some(30.0),
            Some(30.0),
            Some(30.0),
            Some(10.0),
            Some(30.0),
            Some(1.5),
        ]
    );
}

#[tokio::test]
async fn a_type_that_does_not_run_yet_is_accepted_and_warns_without_running() {
    let bench = Bench::new();
    let hooks = json!({ "PreToolUse": [{ "hooks": [
        { "type": "agent", "prompt": "confira" },
        { "type": "prompt", "prompt": "confira" },
        { "type": "mcp_tool", "server": "s", "tool": "t" },
    ] }] });

    let outcome = bench.fire(&hooks, &bash("ls")).await;

    assert_eq!(outcome.refusal, None);
    assert_eq!(
        notices(&outcome),
        ["agent", "prompt", "mcp_tool"]
            .map(|kind| (
                HookNoticeKind::Skipped,
                format!("o Trama aceita hooks do tipo `{kind}` e ainda não os roda")
            ))
            .to_vec()
    );
}

#[tokio::test]
async fn a_matcher_in_an_event_without_matcher_is_ignored_even_when_it_is_not_a_regex() {
    let bench = Bench::new();
    let script = bench.script(&Answer::code(2).stderr("parado"));

    let parsed = parse(&block(HookEvent::Stop, Some("Edit("), &[command(&script)]));
    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    let outcome = bench
        .fire(
            &block(HookEvent::Stop, Some("NadaCasa"), &[command(&script)]),
            &firing(HookEvent::Stop, Some("outra coisa")),
        )
        .await;

    assert_eq!(outcome.refusal, deny("parado"));
}

#[tokio::test]
async fn the_matcher_of_a_stop_failure_takes_only_letters_digits_underscore_and_bar_as_names() {
    let bench = Bench::new();
    let failed = firing(HookEvent::StopFailure, Some("server_error"));
    let mut ran = Vec::new();

    for (number, matcher) in [
        "rate_limit|server_error",
        "rate_limit, server_error",
        "rate_limit",
    ]
    .into_iter()
    .enumerate()
    {
        let script = bench.script(&Answer::code(0));
        let outcome = bench
            .fire(
                &block(HookEvent::StopFailure, Some(matcher), &[command(&script)]),
                &failed,
            )
            .await;
        assert_eq!(outcome, Outcome::default(), "{matcher}");
        ran.push(bench.received(number).is_some());
    }

    // Com vírgula e espaço, o matcher do StopFailure vira uma regex, que não acha o texto inteiro.
    assert_eq!(ran, [true, false, false]);
}

#[tokio::test]
async fn the_input_has_the_common_fields_and_the_ones_of_the_event() {
    let bench = Bench::new();
    let script = bench.script(&Answer::code(0));

    bench
        .fire(
            &block(HookEvent::PreToolUse, Some("Bash"), &[command(&script)]),
            &bash("git status"),
        )
        .await;

    assert_eq!(
        bench.received(0).unwrap(),
        json!({
            "session_id": "thread",
            "cwd": bench.root().display().to_string(),
            "hook_event_name": "PreToolUse",
            "tool_name": "Bash",
            "tool_input": { "command": "git status" },
        })
    );
}
