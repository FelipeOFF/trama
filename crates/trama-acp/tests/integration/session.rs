#![cfg(test)]

//! O `session/new` da thread, contra o agente falso.

use crate::common;

use common::{CHECKOUT, FakeAgent, Script, start, within};
use serde_json::json;
use trama_acp::{Agent, SessionBinding, SessionSetup};
use trama_core::ThreadId;

#[tokio::test]
async fn a_declared_agent_gets_no_claude_code_meta_on_new_and_resumed_sessions() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {}}))
            .new_session("sess-1")
            .expect("session/resume")
            .reply(json!({})),
    );
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT);

    within(agent.open_session(&setup)).await.unwrap();
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };
    within(agent.resume_session(&setup, &binding))
        .await
        .unwrap();

    assert_eq!(fake.params("session/new"), [json!({"cwd": CHECKOUT})]);
    assert_eq!(
        fake.params("session/resume")[0].get("_meta"),
        None,
        "{:?}",
        fake.params("session/resume")
    );
}

#[tokio::test]
async fn a_new_session_works_in_the_checkout_and_carries_the_thread_env_and_the_claude_options() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;
    let thread = ThreadId::new();

    let session = within(agent.new_session(thread, CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(session.id().as_str(), "sess-1");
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
                    "/trama-test/workspace/AGENT.md",
                    "/trama-test/workspace/.claude/CLAUDE.md",
                    "/trama-test/CLAUDE.md",
                    "/trama-test/CLAUDE.local.md",
                    "/trama-test/AGENTS.md",
                    "/trama-test/AGENT.md",
                    "/trama-test/.claude/CLAUDE.md",
                    "/CLAUDE.md",
                    "/CLAUDE.local.md",
                    "/AGENTS.md",
                    "/AGENT.md",
                    "/.claude/CLAUDE.md",
                ]},
            }}},
        })]
    );
}

#[tokio::test]
async fn exclusoes_preservam_workspace_home_e_claude_com_caminhos_canonicos() {
    use std::os::unix::fs::symlink;
    use trama_acp::SessionSetup;
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let fora = home.join("fora");
    let workspace = fora.join("workspace");
    let checkout = workspace.join("checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    std::fs::create_dir_all(home.join(".claude")).unwrap();
    let alias = dir.path().join("alias");
    symlink(&home, &alias).unwrap();
    // O destino pessoal continua permitido mesmo quando acessado por um ancestral.
    symlink(home.join(".claude"), fora.join(".claude")).unwrap();
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;
    let setup = SessionSetup::new(ThreadId::new(), alias.join("fora/workspace/checkout"))
        .workspace(&workspace)
        .home(&home);
    within(agent.open_session(&setup)).await.unwrap();
    let params = &fake.params("session/new")[0];
    let excludes = params["_meta"]["claudeCode"]["options"]["settings"]["claudeMdExcludes"]
        .as_array()
        .unwrap();
    let home = home.canonicalize().unwrap();
    let workspace = workspace.canonicalize().unwrap();
    assert_eq!(params["cwd"], json!(checkout.canonicalize().unwrap()));
    for name in [
        "CLAUDE.md",
        "CLAUDE.local.md",
        "AGENTS.md",
        "AGENT.md",
        ".claude/CLAUDE.md",
    ] {
        assert!(!excludes.contains(&json!(home.join(name))), "{name}");
        assert!(!excludes.contains(&json!(workspace.join(name))), "{name}");
    }
    assert!(excludes.contains(&json!(fora.canonicalize().unwrap().join("AGENT.md"))));
    assert!(
        excludes
            .iter()
            .all(|path| !path.as_str().unwrap().contains("/alias/"))
    );
}

#[tokio::test]
async fn personal_instruction_symlinks_keep_their_canonical_targets_allowed() {
    use std::os::unix::fs::symlink;
    use trama_acp::SessionSetup;

    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    let shared = dir.path().join("personal");
    let checkout = home.join("workspace/checkout");
    std::fs::create_dir_all(&checkout).unwrap();
    std::fs::create_dir_all(&shared).unwrap();
    std::fs::write(shared.join("CLAUDE.md"), "instruções pessoais").unwrap();
    symlink(&shared, home.join(".claude")).unwrap();
    symlink(shared.join("CLAUDE.md"), home.join("CLAUDE.md")).unwrap();
    symlink(&shared, home.join("workspace/.claude")).unwrap();
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1"));
    let agent = start(&fake).await;
    let setup = SessionSetup::new(ThreadId::new(), &checkout).home(&home);

    within(agent.open_session(&setup)).await.unwrap();

    let params = &fake.params("session/new")[0];
    let excludes = params["_meta"]["claudeCode"]["options"]["settings"]["claudeMdExcludes"]
        .as_array()
        .unwrap();
    assert!(!excludes.contains(&json!(shared.join("CLAUDE.md").canonicalize().unwrap())));
}
