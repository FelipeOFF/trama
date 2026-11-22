//! Os hooks de um disparo que rodaram bem, pela API do motor (I13 do grill do M4b): é depois de
//! rodar bem que um hook `once` de skill sai. Como no Claude Code, uma falha, um exit 2 e o fim do
//! prazo deixam o hook no lugar, e um hook que não roda ou que roda em segundo plano não conta.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use crate::common;

use common::{Answer, Bench, command, command_with, hooks_of, tool};
use serde_json::json;
use tokio_util::sync::CancellationToken;
use trama_core::HookEvent;

#[tokio::test]
async fn the_hooks_that_ran_well_are_given_by_their_position_among_the_hooks_fired() {
    let bench = Bench::new();
    let quiet = bench.script(&Answer::code(0));
    let denies = bench.script(&Answer::json(&json!({ "hookSpecificOutput": {
        "hookEventName": "PreToolUse",
        "permissionDecision": "deny",
    } })));
    let blocks = bench.script(&Answer::code(2).stderr("não"));
    let fails = bench.script(&Answer::code(1));
    let decides = bench.script(&Answer::code(1).stdout("{}"));
    let invalid = bench.script(&Answer::code(0).stdout("{quebrado}"));
    let late = bench.script(&Answer::code(0).sleep(5.0));
    let hooks = json!({ "PreToolUse": [
        { "matcher": "Read", "hooks": [command(&quiet)] },
        { "matcher": "Bash", "hooks": [
            command(&quiet),
            command(&denies),
            command(&blocks),
            command(&fails),
            command(&decides),
            command(&invalid),
            command_with(&late, &json!({ "timeout": 0.2 })),
            { "type": "http", "url": "http://127.0.0.1:9" },
            command_with(&quiet, &json!({ "async": true })),
        ] },
    ] });

    let hooks = hooks_of(&hooks);
    let tracked = bench
        .engine
        .fire_tracked(
            &hooks,
            &bench.session(),
            &tool(HookEvent::PreToolUse, "Bash", &json!({ "command": "ls" })),
            &CancellationToken::new(),
        )
        .await;

    assert_eq!(tracked.succeeded, [1, 2, 5]);
    assert!(tracked.outcome.refusal.is_some(), "{:?}", tracked.outcome);
}
