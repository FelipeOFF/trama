//! O `if` de um hook pela API do motor (§3.2 de `docs/research/m4b-claude-code-hooks.md`): uma
//! regra de permissão do Claude Code que só vale nos eventos de tool e filtra a chamada.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{Answer, Bench, block, command_with, firing, tool};
use serde_json::{Value, json};
use trama_core::HookEvent;
use trama_hooks::{Firing, Place, Rule, parse};

/// Se um hook com este `if` roda nesta chamada.
async fn runs(bench: &Bench, rule: &str, firing: &Firing) -> bool {
    let script = bench.script(&Answer::code(2).stderr("rodou"));
    let outcome = bench
        .fire(
            &block(
                firing.event,
                None,
                &[command_with(&script, &json!({ "if": rule }))],
            ),
            firing,
        )
        .await;
    outcome.refusal.is_some() || !outcome.context.is_empty()
}

fn bash(command: &str) -> Firing {
    tool(
        HookEvent::PreToolUse,
        "Bash",
        &json!({ "command": command }),
    )
}

#[tokio::test]
async fn a_bash_rule_checks_each_subcommand_without_the_leading_assignments() {
    let bench = Bench::new();

    let cases = [
        ("Bash(git *)", "FOO=bar git push", true),
        ("Bash(git *)", "npm test && git push", true),
        ("Bash(git *)", "npm test; ls | wc -l", false),
        ("Bash(git *)", "git", true),
        ("Bash(git *)", "gitk", false),
        ("Bash(rm *)", "echo $(rm -rf /)", true),
        ("Bash(rm *)", "echo `rm -rf /`", true),
        ("Bash(rm *)", "echo $(date)", false),
        ("Bash(rm *)", "echo 'rm -rf /'", false),
        ("Bash(npm run test:*)", "npm run test --watch", true),
        ("Bash(npm run test:*)", "npm run build", false),
        ("Bash(ls*)", "lsof", true),
        ("Bash", "qualquer coisa", true),
        ("Bash(*)", "qualquer coisa", true),
    ];
    for (rule, command, expected) in cases {
        assert_eq!(
            runs(&bench, rule, &bash(command)).await,
            expected,
            "{rule} × {command}"
        );
    }
}

#[tokio::test]
async fn a_bash_rule_beyond_the_command_name_runs_on_an_expansion_it_cannot_resolve() {
    let bench = Bench::new();

    assert!(runs(&bench, "Bash(git push *)", &bash("echo $(date)")).await);
    assert!(runs(&bench, "Bash(git push *)", &bash("echo $BRANCH")).await);
    assert!(!runs(&bench, "Bash(git push *)", &bash("echo date")).await);
}

#[tokio::test]
async fn a_command_that_cannot_be_split_runs_the_hook() {
    let bench = Bench::new();

    for command in ["echo 'sem fim", "echo $(sem fim", "echo `sem fim"] {
        assert!(
            runs(&bench, "Bash(rm *)", &bash(command)).await,
            "{command}"
        );
    }
}

#[tokio::test]
async fn a_rule_of_another_tool_does_not_run_the_hook() {
    let bench = Bench::new();
    let read = tool(
        HookEvent::PreToolUse,
        "Read",
        &json!({ "file_path": bench.root().join("a.ts").display().to_string() }),
    );

    assert!(!runs(&bench, "Bash(git *)", &read).await);
    assert!(runs(&bench, "Read", &read).await);
}

#[tokio::test]
async fn a_file_rule_matches_the_path_like_a_gitignore() {
    let bench = Bench::new();
    let root = bench.root();
    let edit = |path: &str| {
        tool(
            HookEvent::PostToolUse,
            "Edit",
            &json!({ "file_path": root.join(path).display().to_string() }),
        )
    };

    let cases = [
        ("Edit(*.ts)", "src/deep/a.ts", true),
        ("Edit(*.ts)", "src/a.rs", false),
        ("Edit(/src/**)", "src/deep/a.rs", true),
        ("Edit(/src/**)", "lib/src/a.rs", false),
        ("Edit(./lib/*.rs)", "lib/a.rs", true),
        ("Edit(./lib/*.rs)", "lib/deep/a.rs", false),
        ("Edit(docs/)", "docs/guia/a.md", true),
        ("Edit(src/**/*.ts)", "src/a.ts", true),
        ("Edit(src/**/*.ts)", "src/x/y/a.ts", true),
        ("Edit(a?.md)", "ab.md", true),
    ];
    for (rule, path, expected) in cases {
        assert_eq!(
            runs(&bench, rule, &edit(path)).await,
            expected,
            "{rule} × {path}"
        );
    }
}

#[tokio::test]
async fn a_file_rule_can_start_at_the_disk_root_or_at_the_home() {
    let bench = Bench::new();
    let home_file = bench.home().join(".env");
    let read = |path: &std::path::Path| {
        tool(
            HookEvent::PreToolUse,
            "Read",
            &json!({ "file_path": path.display().to_string() }),
        )
    };
    let absolute = format!("Read(/{})", bench.home().join("*.env").display());

    assert!(runs(&bench, "Read(~/.env)", &read(&home_file)).await);
    assert!(!runs(&bench, "Read(~/.env)", &read(&bench.root().join(".env"))).await);
    assert!(runs(&bench, &absolute, &read(&bench.home().join("prod.env"))).await);
    assert!(
        !runs(
            &bench,
            "Read(/a.txt)",
            &read(std::path::Path::new("/a.txt"))
        )
        .await
    );
}

#[tokio::test]
async fn a_search_without_a_path_is_checked_at_the_root_of_the_checkout() {
    let bench = Bench::new();
    let grep = tool(HookEvent::PreToolUse, "Grep", &json!({ "pattern": "TODO" }));

    assert!(runs(&bench, "Grep(./**)", &grep).await);
}

#[tokio::test]
async fn a_web_fetch_rule_matches_the_host_of_the_url() {
    let bench = Bench::new();
    let fetch = |url: &str| tool(HookEvent::PreToolUse, "WebFetch", &json!({ "url": url }));

    assert!(
        runs(
            &bench,
            "WebFetch(domain:example.com)",
            &fetch("https://user@Example.com:8080/a?b")
        )
        .await
    );
    assert!(
        !runs(
            &bench,
            "WebFetch(domain:example.com)",
            &fetch("https://evil.com/example.com")
        )
        .await
    );
    assert!(
        runs(
            &bench,
            "WebFetch(domain:*.example.com)",
            &fetch("http://api.example.com")
        )
        .await
    );
    assert!(runs(&bench, "WebFetch(https://x)", &fetch("http://y")).await);
}

#[tokio::test]
async fn a_mcp_rule_can_name_the_whole_server() {
    let bench = Bench::new();
    let call = tool(HookEvent::PreToolUse, "mcp__memory__create", &json!({}));

    assert!(runs(&bench, "mcp__memory", &call).await);
    assert!(runs(&bench, "mcp__memory__*", &call).await);
    assert!(runs(&bench, "mcp__memory__create", &call).await);
    assert!(!runs(&bench, "mcp__mem", &call).await);
    assert!(!runs(&bench, "mcp__other", &call).await);
}

#[tokio::test]
async fn a_rule_with_arguments_of_another_tool_runs_the_hook_when_the_name_matches() {
    let bench = Bench::new();
    let skill = tool(
        HookEvent::PostToolUseFailure,
        "Skill",
        &json!({ "skill": "deploy" }),
    );

    assert!(runs(&bench, "Skill(deploy)", &skill).await);
}

#[tokio::test]
async fn outside_the_tool_events_a_hook_with_if_never_runs() {
    let bench = Bench::new();

    for event in [
        HookEvent::UserPromptSubmit,
        HookEvent::Stop,
        HookEvent::SessionStart,
    ] {
        let mut fired = firing(event, None);
        fired.fields.insert("tool_name".to_owned(), "Bash".into());
        assert!(!runs(&bench, "Bash", &fired).await, "{event}");
    }
}

#[test]
fn an_if_that_is_not_a_permission_rule_is_left_out_with_a_problem() {
    for rule in [
        "",
        "Bash(git *",
        "Bash(a) && Bash(b)",
        "Bash (git)",
        "Bash)",
    ] {
        let parsed = parse(&json!({ "PreToolUse": [{ "hooks": [
            { "type": "command", "command": "x", "if": rule },
        ] }] }));

        assert!(parsed.hooks.is_empty(), "{rule:?}");
        assert_eq!(
            parsed.problems[0].at, "hooks.PreToolUse[0].hooks[0]",
            "{rule:?}"
        );
        assert!(
            parsed.problems[0].message.contains("regra de permissão"),
            "{rule:?}"
        );
    }
}

#[test]
fn a_rule_without_parentheses_or_with_empty_ones_names_only_the_tool() {
    let place = Place {
        root: std::path::Path::new("/r"),
        home: None,
    };
    let input = Value::Null;

    assert_eq!(
        Rule::parse(" Bash() ").unwrap(),
        Rule {
            tool: "Bash".to_owned(),
            specifier: None
        }
    );
    assert!(Rule::parse("Bash").unwrap().matches("Bash", &input, place));
    assert!(Rule::parse("Bash(echo (a))").unwrap().matches(
        "Bash",
        &json!({"command": "echo (a)"}),
        place
    ));
    assert!(!Rule::parse("Read(~/x)").unwrap().matches(
        "Read",
        &json!({"file_path": "/h/x"}),
        place
    ));
}

#[tokio::test]
async fn an_alias_of_the_tool_matches_the_matcher_and_the_rule_like_its_name() {
    let bench = Bench::new();
    let mut call = tool(
        HookEvent::PreToolUse,
        "mcp__perto__echo",
        &json!({ "text": "oi" }),
    );
    call.aliases = vec!["mcp__longe__echo".to_owned()];
    let script = bench.script(&Answer::code(2).stderr("rodou"));
    let matched = |matcher: &str| {
        block(
            HookEvent::PreToolUse,
            Some(matcher),
            &[command_with(&script, &json!({}))],
        )
    };

    let by_alias = bench.fire(&matched("mcp__longe__.*"), &call).await;
    let by_other = bench.fire(&matched("mcp__outro__.*"), &call).await;

    assert!(
        by_alias.refusal.is_some(),
        "o matcher não casou o outro nome"
    );
    assert_eq!(by_other.refusal, None);
    assert!(runs(&bench, "mcp__longe", &call).await);
    assert!(!runs(&bench, "mcp__outro", &call).await);
}
