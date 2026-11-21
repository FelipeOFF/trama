//! A leitura de um bloco `hooks` no schema do Claude Code pela API do motor: o que vale entra, e o
//! que não vale fica de fora com o lugar e o motivo, sem derrubar o resto do bloco.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::time::Duration;

use serde_json::json;
use trama_core::HookEvent;
use trama_hooks::{COMMAND_TIMEOUT, Command, Handler, Problem, parse};

fn problem(at: &str, message: &str) -> Problem {
    Problem {
        at: at.to_owned(),
        message: message.to_owned(),
    }
}

#[test]
fn each_hook_of_a_group_comes_with_the_event_and_the_matcher_of_the_group() {
    let parsed = parse(&json!({
        "PostToolUse": [
            { "matcher": "Edit|Write", "hooks": [
                { "type": "command", "command": "prettier --write", "timeout": 30 },
                { "type": "command", "command": "lint", "args": ["--fix", "."] },
            ] },
        ],
        "StopFailure": [{ "matcher": "rate_limit", "hooks": [{ "type": "http", "url": "http://x" }] }],
    }));

    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    let hooks: Vec<_> = parsed
        .hooks
        .iter()
        .map(|hook| {
            (
                hook.event,
                hook.handler.clone(),
                hook.matcher.matches("Write"),
            )
        })
        .collect();
    assert_eq!(
        hooks,
        [
            (
                HookEvent::PostToolUse,
                Handler::Command(Command {
                    command: "prettier --write".to_owned(),
                    args: None,
                    timeout: Some(Duration::from_secs(30)),
                }),
                true,
            ),
            (
                HookEvent::PostToolUse,
                Handler::Command(Command {
                    command: "lint".to_owned(),
                    args: Some(vec!["--fix".to_owned(), ".".to_owned()]),
                    timeout: None,
                }),
                true,
            ),
            (
                HookEvent::StopFailure,
                Handler::NotRun("http".to_owned()),
                false
            ),
        ]
    );
    assert_eq!(parsed.hooks[1].handler.label(), "lint --fix .");
    assert_eq!(parsed.hooks[2].handler.label(), "http");
}

#[test]
fn a_command_without_a_timeout_has_the_ten_minutes_of_the_claude_code() {
    let command = Command {
        command: "true".to_owned(),
        args: None,
        timeout: None,
    };

    assert_eq!(COMMAND_TIMEOUT, Duration::from_secs(600));
    assert_eq!(command.timeout(), COMMAND_TIMEOUT);
}

#[test]
fn what_does_not_hold_is_left_out_with_where_it_is_and_why() {
    let parsed = parse(&json!({
        "PreToolUze": [],
        "PreToolUse": [
            { "matcher": "Bash", "hooks": [
                { "type": "comando", "command": "true" },
                { "type": "command", "command": "   " },
                { "type": "command", "command": "true", "timeout": 1e300 },
                { "type": "command", "command": "fica" },
            ] },
            { "hooks": "nenhum" },
        ],
        "Stop": {},
    }));

    assert_eq!(parsed.hooks.len(), 1);
    assert_eq!(parsed.hooks[0].handler.label(), "fica");
    let problems: Vec<(String, String)> = parsed
        .problems
        .into_iter()
        .map(|problem| (problem.at, problem.message))
        .collect();
    let at: Vec<&str> = problems.iter().map(|(at, _)| at.as_str()).collect();
    assert_eq!(
        at,
        [
            "hooks.PreToolUze",
            "hooks.PreToolUse[0].hooks[0]",
            "hooks.PreToolUse[0].hooks[1]",
            "hooks.PreToolUse[0].hooks[2]",
            "hooks.PreToolUse[1]",
            "hooks.Stop",
        ]
    );
    let messages: Vec<&str> = problems
        .iter()
        .map(|(_, message)| message.as_str())
        .collect();
    assert_eq!(
        [
            messages[0],
            messages[1],
            messages[2],
            messages[3],
            messages[5]
        ],
        [
            "o evento não existe no Claude Code",
            "o tipo `comando` não existe no Claude Code",
            "o hook `command` precisa de `command`",
            "o `timeout` precisa ser um número de segundos ≥ 0",
            "precisa ser uma lista de grupos",
        ]
    );
    assert!(messages[4].contains("invalid type"), "{messages:?}");
    assert_eq!(
        parse(&json!([])).problems,
        [problem("hooks", "precisa ser um objeto com os eventos")]
    );
}

#[test]
fn two_hooks_are_the_same_hook_by_the_key_of_the_claude_code() {
    let parsed = parse(&json!({
        "PreToolUse": [{ "matcher": "Bash", "hooks": [
            { "type": "command", "command": "fmt" },
            { "type": "command", "command": "fmt", "shell": "bash", "timeout": 5, "async": true },
            { "type": "command", "command": "fmt", "shell": "powershell" },
            { "type": "command", "command": "fmt", "args": [] },
            { "type": "command", "command": "fmt", "if": "Bash(git *)" },
            { "type": "http", "url": "http://a", "headers": { "X": "1" } },
            { "type": "http", "url": "http://a", "timeout": 3 },
            { "type": "http", "url": "http://b" },
            { "type": "mcp_tool", "server": "s", "tool": "t" },
            { "type": "mcp_tool", "server": "s", "tool": "t", "input": {} },
            { "type": "mcp_tool", "server": "s", "tool": "t", "input": { "a": 1 } },
            { "type": "mcp_tool", "server": "s", "tool": "u" },
            { "type": "prompt", "prompt": "Pode?", "model": "haiku" },
            { "type": "prompt", "prompt": "Pode?" },
            { "type": "agent", "prompt": "Pode?" },
        ] }],
        "Stop": [{ "hooks": [{ "type": "command", "command": "fmt" }] }],
    }));

    assert!(parsed.problems.is_empty(), "{:?}", parsed.problems);
    let same: [&[usize]; 11] = [
        &[0, 1, 15],
        &[2],
        &[3],
        &[4],
        &[5, 6],
        &[7],
        &[8, 9],
        &[10],
        &[11],
        &[12, 13],
        &[14],
    ];
    let class = |index: usize| same.iter().position(|class| class.contains(&index));
    for (a, first) in parsed.hooks.iter().enumerate() {
        for (b, second) in parsed.hooks.iter().enumerate() {
            assert_eq!(
                first.identity == second.identity,
                class(a) == class(b),
                "os hooks {a} e {b}"
            );
        }
    }
}
