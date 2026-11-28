//! A sessão de cada thread no Claude Agent (G07): aberta no primeiro turno, reaproveitada nos
//! seguintes, retomada sem replay por outro runtime e trocada, com o handoff do transcript que o
//! agente ainda não viu, quando ele a perdeu.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{message_end, message_start, text_block};
use common::{Env, Reply, TestServer, finish};
use serde_json::json;
use trama_core::external::{SessionBinding, SessionId};
use trama_core::{Effort, ThreadId, TurnState};
use trama_runtime::{ModelSpec, Prompt, Runtime, TurnEvent, TurnHandle};

fn claude(text: &str) -> Prompt {
    Prompt::text(text).with_model(ModelSpec::new("claude-agent", "default"))
}

async fn start(env: &Env, prompt: Prompt) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(opened.opened.checkout.id, prompt)
        .await
        .unwrap()
}

async fn prompt(runtime: &Runtime, thread: ThreadId, text: &str) -> TurnHandle {
    runtime
        .prompt_thread(thread, Prompt::text(text))
        .await
        .unwrap()
        .started()
        .unwrap()
}

/// O primeiro turno da thread: a sessão `sess-1`, que responde "Olá, mundo".
fn first_turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá, mundo")
        .idle("sess-1", "end_turn")
}

/// O texto de cada bloco dos prompts que o agente recebeu, prompt a prompt.
fn prompts(fake: &FakeAgent) -> Vec<Vec<String>> {
    fake.params("session/prompt")
        .iter()
        .map(|params| {
            params["prompt"]
                .as_array()
                .unwrap()
                .iter()
                .map(|block| common::without_path_block(block["text"].as_str().unwrap()))
                .collect()
        })
        .collect()
}

const fn completed(state: &TurnState) -> bool {
    matches!(state, TurnState::Completed { .. })
}

#[tokio::test(flavor = "multi_thread")]
async fn the_live_acp_session_is_resumed_when_its_attached_directories_change() {
    let server = TestServer::start().await;
    let resume = |script: Script| {
        script
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn")
    };
    let fake = FakeAgent::new([resume(resume(first_turn()))]);
    let env = Env::with_agent(&server, &fake).await;
    let handle = start(&env, claude("Oi")).await;
    let thread = handle.thread();
    finish(handle).await;
    let extra = std::fs::canonicalize(env.dir.path()).unwrap().join("docs");
    std::fs::create_dir(&extra).unwrap();
    env.runtime
        .attach_project(thread, &extra, None)
        .await
        .unwrap();
    let (_, attached) = finish(prompt(&env.runtime, thread, "Leia docs").await).await;
    assert!(completed(&attached.turn.state));
    assert!(env.runtime.detach_project(thread, "docs").await.unwrap());
    let (_, detached) = finish(prompt(&env.runtime, thread, "Continue").await).await;
    assert!(completed(&detached.turn.state));

    let resumed = fake.params("session/resume");
    assert_eq!(resumed.len(), 2);
    assert_eq!(resumed[0]["additionalDirectories"], json!([extra]));
    assert!(
        resumed[1]["additionalDirectories"]
            .as_array()
            .is_none_or(Vec::is_empty)
    );
    assert_eq!(
        resumed[0]["cwd"],
        json!(std::fs::canonicalize(env.project()).unwrap())
    );
    assert_eq!(resumed[1]["cwd"], resumed[0]["cwd"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_next_turn_of_the_thread_goes_to_its_open_session() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([first_turn().accept_prompt().idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;

    let (_, second) = finish(prompt(&env.runtime, first.turn.thread_id, "Tchau").await).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(second.turn.model.provider_id, "claude-agent");
    assert_eq!(fake.params("session/new").len(), 1);
    assert!(fake.params("session/resume").is_empty());
    assert_eq!(prompts(&fake), [["Oi"], ["Tchau"]]);
    assert_eq!(
        env.other_connection()
            .session_binding(first.turn.thread_id)
            .unwrap()
            .map(|binding| binding.cursor),
        Some(Some(second.turn.id))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_runtime_resumes_the_session_of_the_thread_without_replay() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn(),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    let other = env.reopen_with_agent(&server, &fake).await;

    let (_, second) = finish(prompt(&other, first.turn.thread_id, "Tchau").await).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    let resumed = fake.params("session/resume");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0]["sessionId"], "sess-1");
    let project = env.project().canonicalize().unwrap();
    assert_eq!(resumed[0]["cwd"], json!(project));
    assert_eq!(fake.params("session/new").len(), 1);
    assert_eq!(prompts(&fake), [["Oi"], ["Tchau"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_persisted_agent_model_keeps_its_effort_ahead_of_invalid_settings() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn(),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    std::fs::write(
        env.runtime.instance().settings(),
        r#"{"model": "sem-provider"}"#,
    )
    .unwrap();
    let chosen: ModelSpec = "claude-agent/default[effort=high]".parse().unwrap();
    let (_, first) = finish(start(&env, Prompt::text("Oi").with_model(chosen.clone())).await).await;
    let other = env.reopen_with_agent(&server, &fake).await;

    let (_, second) = finish(prompt(&other, first.turn.thread_id, "Tchau").await).await;

    assert!(completed(&first.turn.state), "{:?}", first.turn.state);
    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(second.turn.model.effort, Some(Effort::High));
    let transcript = env
        .other_connection()
        .load_transcript(first.turn.thread_id)
        .unwrap();
    assert_eq!(transcript.turns.len(), 2);
    for record in transcript.turns {
        assert_eq!(record.turn.model, chosen.model_ref());
    }
    assert_eq!(fake.params("session/resume").len(), 1);
    assert_eq!(prompts(&fake), [["Oi"], ["Tchau"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_the_agent_lost_is_replaced_and_gets_what_it_has_not_seen() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn(),
        Script::handshake()
            .expect("session/resume")
            .fail(-32002, "Session not found")
            .new_session("sess-2", &[model_option("default")])
            .accept_prompt()
            .idle("sess-2", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    let thread = first.turn.thread_id;
    let other = env.reopen_with_agent(&server, &fake).await;

    let (_, second) = finish(prompt(&other, thread, "Tchau").await).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    let sent = prompts(&fake);
    assert_eq!(sent.len(), 2);
    let [history, text] = sent[1].as_slice() else {
        panic!("esperava o handoff e o prompt: {sent:?}");
    };
    assert!(history.starts_with("<trama-thread-history>"), "{history}");
    assert!(
        history.contains("[user]\nOi\n\n[assistant]\nOlá, mundo"),
        "{history}"
    );
    assert_eq!(text, "Tchau");
    let project = env.project().canonicalize().unwrap();
    assert_eq!(
        env.other_connection().session_binding(thread).unwrap(),
        Some(SessionBinding {
            session_id: SessionId::new("sess-2"),
            cwd: project,
            cursor: Some(second.turn.id),
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_whose_agent_process_ended_is_resumed_in_the_next_process() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn().exit(0),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    fake.gone(0).await;

    let (_, second) = finish(prompt(&env.runtime, first.turn.thread_id, "Tchau").await).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(fake.launched(), 2);
    let resumed = fake.params("session/resume");
    assert_eq!(resumed.len(), 1);
    assert_eq!(resumed[0]["sessionId"], "sess-1");
    assert_eq!(prompts(&fake), [["Oi"], ["Tchau"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_resumed_session_uses_the_requested_model_after_the_process_ends() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn().exit(0),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .expect("session/set_config_option")
            .reply(json!({"configOptions": [model_option("opus")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    fake.gone(0).await;

    let handle = env
        .runtime
        .prompt_thread(
            first.turn.thread_id,
            Prompt::text("Continua").with_model(ModelSpec::new("claude-agent", "opus")),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, second) = finish(handle).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(second.turn.model.model_id, "opus");
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
    assert_eq!(prompts(&fake), [["Oi"], ["Continua"]]);
}

/// O processo saiu, mas um filho dele ainda segura a saída: o runtime já sabe que ele acabou
/// quando o sistema o recolhe, e o turno seguinte retoma a sessão num processo novo em vez de
/// falar com o que saiu.
#[tokio::test(flavor = "multi_thread")]
async fn a_session_is_resumed_in_a_new_process_while_a_child_of_the_ended_one_holds_its_output() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([
        first_turn()
            .spawn_holding_output(&["/bin/sleep", "30"])
            .exit(0),
        Script::handshake()
            .expect("session/resume")
            .reply(json!({"configOptions": [model_option("default")]}))
            .expect("session/set_config_option")
            .reply(json!({"configOptions": [model_option("opus")]}))
            .accept_prompt()
            .idle("sess-1", "end_turn"),
    ]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    fake.gone(0).await;

    let handle = env
        .runtime
        .prompt_thread(
            first.turn.thread_id,
            Prompt::text("Continua").with_model(ModelSpec::new("claude-agent", "opus")),
        )
        .await
        .unwrap()
        .started()
        .unwrap();
    let (_, second) = finish(handle).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(fake.launched(), 2);
    assert_eq!(fake.params("session/resume")[0]["sessionId"], "sess-1");
    assert_eq!(prompts(&fake), [["Oi"], ["Continua"]]);
}

#[tokio::test(flavor = "multi_thread")]
async fn moving_the_checkout_replaces_the_cached_session_and_hands_off_the_transcript() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([first_turn()
        .new_session("sess-2", &[model_option("default")])
        .accept_prompt()
        .idle("sess-2", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, claude("Oi")).await).await;
    let moved = env.dir.path().join("movido");
    std::fs::rename(env.project(), &moved).unwrap();
    let opened = env.runtime.open_workspace(&moved).await.unwrap();

    let (_, second) = finish(prompt(&env.runtime, first.turn.thread_id, "Continua").await).await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    assert_eq!(fake.params("session/new").len(), 2);
    assert_eq!(
        fake.params("session/new")[1]["cwd"],
        json!(opened.opened.checkout.root)
    );
    assert_eq!(fake.params("session/prompt")[1]["sessionId"], "sess-2");
    let sent = prompts(&fake);
    assert!(sent[1][0].contains("[user]\nOi\n\n[assistant]\nOlá, mundo"));
    assert_eq!(sent[1][1], "Continua");
    assert_eq!(
        env.other_connection()
            .session_binding(first.turn.thread_id)
            .unwrap(),
        Some(SessionBinding {
            session_id: SessionId::new("sess-2"),
            cwd: moved.canonicalize().unwrap(),
            cursor: Some(second.turn.id),
        })
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thread_that_talked_to_a_provider_hands_its_transcript_to_the_claude_agent() {
    let server = TestServer::start().await;
    server.reply(Reply::sse(
        message_start("msg_1", 12)
            + &text_block(0, &["Olá do provider"])
            + &message_end("end_turn", 7),
    ));
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let (_, first) = finish(start(&env, Prompt::text("Oi")).await).await;

    let (_, second) = finish(
        env.runtime
            .prompt_thread(first.turn.thread_id, claude("Continua"))
            .await
            .unwrap()
            .started()
            .unwrap(),
    )
    .await;

    assert!(completed(&second.turn.state), "{:?}", second.turn.state);
    let sent = prompts(&fake);
    assert_eq!(sent.len(), 1);
    assert!(
        sent[0][0].contains("[user]\nOi\n\n")
            && sent[0][0].contains("[assistant]\nOlá do provider"),
        "{sent:?}"
    );
    assert_eq!(sent[0][1], "Continua");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_during_the_agent_turn_waits_in_the_queue_and_the_next_turn_takes_it_to_the_session()
 {
    let server = TestServer::start().await;
    // O turno do agente só acaba depois de o prompt novo entrar na fila.
    let gates = tempfile::tempdir().unwrap();
    let go = gates.path().join("pode-acabar");
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .wait_for_file(&go)
        .idle("sess-1", "end_turn")
        .accept_prompt()
        .chunk("sess-1", "msg-2", "Até mais")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let handle = start(&env, claude("Oi")).await;
    let thread = handle.thread();
    fake.wait_for("session/prompt").await;

    let queued = env
        .runtime
        .prompt_thread(thread, Prompt::text("Tchau"))
        .await
        .unwrap()
        .queued()
        .unwrap();
    std::fs::write(&go, "").unwrap();
    let (events, outcome) = finish(handle).await;

    assert_eq!(queued.content, common::text_blocks("Tchau"));
    assert!(completed(&outcome.turn.state), "{:?}", outcome.turn.state);
    assert!(
        events
            .iter()
            .any(|event| matches!(event, TurnEvent::NextTurn { next, .. } if next.turn.id == outcome.turn.id)),
        "{events:?}"
    );
    assert_eq!(prompts(&fake), [["Oi"], ["Tchau"]]);
    assert_eq!(fake.params("session/new").len(), 1);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 2);
    assert!(completed(&transcript.turns[0].turn.state));
}
