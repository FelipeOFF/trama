//! O `session/new` da thread, contra o agente falso.

mod common;

use common::{CHECKOUT, FakeAgent, Script, start, within};
use serde_json::json;
use trama_core::ThreadId;

#[tokio::test]
async fn a_new_session_works_in_the_checkout_and_carries_the_thread_env_and_the_claude_options() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;
    let thread = ThreadId::new();

    let session = within(agent.new_session(thread, CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(session.id(), "sess-1");
    assert_eq!(
        fake.params("session/new"),
        [json!({
            "cwd": "/trama-test/workspace/repo",
            "_meta": {"claudeCode": {"options": {
                "env": {
                    "TRAMA_CURRENT_THREAD_ID": thread.to_string(),
                    "TRAMA_CLI_INTEGRATION": "acp_agent",
                },
                "extraArgs": {"thinking-display": "summarized"},
                "settings": {"claudeMdExcludes": [
                    "/trama-test/workspace/CLAUDE.md",
                    "/trama-test/workspace/CLAUDE.local.md",
                    "/trama-test/workspace/AGENTS.md",
                    "/trama-test/workspace/.claude/CLAUDE.md",
                    "/trama-test/CLAUDE.md",
                    "/trama-test/CLAUDE.local.md",
                    "/trama-test/AGENTS.md",
                    "/trama-test/.claude/CLAUDE.md",
                    "/CLAUDE.md",
                    "/CLAUDE.local.md",
                    "/AGENTS.md",
                    "/.claude/CLAUDE.md",
                ]},
            }}},
        })]
    );
}
