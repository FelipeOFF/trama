//! O turno no Claude Agent pela API do runtime (H02): o agente roda o turno inteiro na sessão da
//! thread, o conteúdo externo chega em eventos e é gravado no turno, e o checkout é sincronizado
//! no fim. O agente é o falso do `trama-acp`.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, TestServer, eventually, finish, next, reply, text_blocks};
use serde_json::{Value, json};
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalEvent, ExternalMessage, MessageKind,
};
use trama_core::{ContentBlock, FailureCategory, ModelRef, Role, StopReason, TurnState};
use trama_db::FileContent;
use trama_runtime::{ModelSpec, Prompt, RuntimeError, TurnEvent, TurnHandle};

/// Abre o projeto como workspace e começa nele uma thread no Claude Agent, no modelo dado.
async fn start(env: &Env, prompt: &str, model: &str) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text(prompt).with_model(ModelSpec::new("claude-agent", model)),
        )
        .await
        .unwrap()
}

fn chunk(message: &str, text: &str) -> TurnEvent {
    TurnEvent::External(ExternalEvent::MessageChunk {
        kind: MessageKind::Agent,
        message_id: message.to_owned(),
        content: ExternalContent::Text {
            text: text.to_owned(),
        },
    })
}

fn agent_message(message: &str, text: &str) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: message.to_owned(),
        content: vec![ExternalContent::Text {
            text: text.to_owned(),
        }],
    }))
}

fn grouped_models(current: &str) -> Value {
    json!({
        "configId": "model", "name": "Modelo", "category": "model",
        "type": "select", "currentValue": current,
        "options": [
            {"groupId": "automatic", "name": "Automático", "options": [
                {"value": "default", "name": "Padrão"},
            ]},
            {"groupId": "claude", "name": "Claude", "options": [
                {"value": "opus", "name": "Opus"},
            ]},
        ],
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn another_connection_sees_the_partial_reply_updated_in_place_before_the_turn_ends() {
    let server = TestServer::start().await;
    // O agente só segue depois de o teste ver cada parcial no banco.
    let gates = tempfile::tempdir().unwrap();
    let (more, end) = (gates.path().join("mais"), gates.path().join("fim"));
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .wait_for_file(&more)
        .chunk("sess-1", "msg-1", ", mundo")
        .wait_for_file(&end)
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let other = env.other_connection();

    let mut handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    assert_eq!(next(&mut handle).await, Some(chunk("msg-1", "Olá")));
    let partial = eventually(&other, thread, |transcript| {
        reply(transcript) == Some([agent_message("msg-1", "Olá")].as_slice())
    });
    assert_eq!(partial.turns[0].turn.state, TurnState::Streaming);
    assert_eq!(common::conversation(&partial.turns[0].messages).len(), 2);
    let saved = &partial.turns[0].messages[1];

    std::fs::write(&more, "").unwrap();
    assert_eq!(next(&mut handle).await, Some(chunk("msg-1", ", mundo")));
    let updated = eventually(&other, thread, |transcript| {
        reply(transcript) == Some([agent_message("msg-1", "Olá, mundo")].as_slice())
    });
    assert_eq!(updated.turns[0].turn.state, TurnState::Streaming);
    assert_eq!(common::conversation(&updated.turns[0].messages).len(), 2);
    assert_eq!(
        common::conversation(&updated.turns[0].messages)[1].id,
        saved.id
    );
    assert_eq!(
        common::conversation(&updated.turns[0].messages)[1].seq,
        saved.seq
    );

    std::fs::write(&end, "").unwrap();
    let (_, outcome) = finish(handle).await;
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    let final_transcript = other.load_transcript(thread).unwrap();
    assert_eq!(final_transcript.turns[0].turn, outcome.turn);
    assert_eq!(
        common::conversation(&final_transcript.turns[0].messages),
        common::conversation(&updated.turns[0].messages)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_in_a_group_is_accepted_and_applied_to_the_session() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .reply(json!({"configOptions": [grouped_models("default")]}))
        .new_session("sess-1", &[grouped_models("default")])
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [grouped_models("opus")]}))
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi", "opus").await).await;

    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.model.model_id, "opus");
    assert_eq!(fake.params("session/options").len(), 1);
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_absent_from_all_groups_is_refused_before_the_thread_is_born() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .reply(json!({"configOptions": [grouped_models("default")]}))]);
    let env = Env::with_agent(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "gpt-5")),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            RuntimeError::UnknownModel { provider, model }
                if provider == "claude-agent" && model == "gpt-5"
        ),
        "{refused:?}"
    );
    assert!(refused.is_usage());
    assert!(
        env.other_connection()
            .list_threads(opened.opened.workspace.id, true)
            .unwrap()
            .is_empty()
    );
    assert!(fake.params("session/new").is_empty());
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_without_a_model_option_uses_the_agent_model_without_setting_it() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (events, outcome) = finish(start(&env, "Oi", "opus").await).await;

    assert!(fake.params("session/set_config_option").is_empty());
    assert_eq!(events[0], chunk("msg-1", "Olá"));
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn authentication_required_by_session_options_fails_the_turn_with_login_instructions() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .fail(-32000, "Authentication required")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    let TurnState::Failed {
        category,
        message,
        resume_at,
    } = &outcome.turn.state
    else {
        panic!("o turno não falhou: {:?}", outcome.turn.state);
    };
    assert_eq!(*category, FailureCategory::Authentication);
    assert_eq!(*resume_at, None);
    assert!(
        message.contains("trama auth login claude-agent"),
        "{message}"
    );
    assert_eq!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns[0]
            .turn,
        outcome.turn
    );
    assert_eq!(fake.params("session/options").len(), 1);
    assert!(fake.params("session/new").is_empty());
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_model_change_fails_the_turn_as_unknown_without_sending_the_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .expect("session/set_config_option")
        .fail(-32602, "Model unavailable")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "opus").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(
            &outcome.turn.state,
            TurnState::Failed { category: FailureCategory::Unknown, message, resume_at: None }
                if message.contains("Model unavailable")
        ),
        "{:?}",
        outcome.turn.state
    );
    assert_eq!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns[0]
            .turn,
        outcome.turn
    );
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_new_session_fails_the_turn_without_sending_the_prompt() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .expect("session/new")
        .fail(-32603, "Session unavailable")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(
            &outcome.turn.state,
            TurnState::Failed { category: FailureCategory::Unknown, message, resume_at: None }
                if message.contains("Session unavailable")
        ),
        "{:?}",
        outcome.turn.state
    );
    assert_eq!(
        env.other_connection()
            .load_transcript(thread)
            .unwrap()
            .turns[0]
            .turn,
        outcome.turn
    );
    assert_eq!(fake.params("session/new").len(), 1);
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_turn_in_the_claude_agent_streams_its_reply_and_records_the_completed_turn() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .chunk("sess-1", "msg-1", ", mundo")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (events, outcome) = finish(handle).await;

    assert_eq!(
        events,
        [
            chunk("msg-1", "Olá"),
            chunk("msg-1", ", mundo"),
            TurnEvent::Synced {
                warnings: Vec::new()
            },
        ]
    );
    assert_eq!(
        outcome.turn.state,
        TurnState::Completed {
            stop: StopReason::EndTurn
        }
    );
    assert_eq!(outcome.turn.usage, None);
    assert_eq!(
        outcome.turn.model,
        ModelRef {
            provider_id: "claude-agent".to_owned(),
            model_id: "default".to_owned(),
            effort: None,
        }
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    let messages: Vec<_> = common::conversation(&transcript.turns[0].messages)
        .iter()
        .map(|message| (message.role, message.content.clone()))
        .collect();
    assert_eq!(
        messages,
        [
            (Role::User, text_blocks("Oi")),
            (Role::Assistant, vec![agent_message("msg-1", "Olá, mundo")]),
        ]
    );
    assert_eq!(
        common::without_path_prompt(&json!(fake.params("session/prompt"))),
        json!([{"sessionId": "sess-1", "prompt": [{"type": "text", "text": "Oi"}]}])
    );
    assert!(server.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_model_of_the_turn_is_applied_to_the_model_option_of_the_session() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [model_option("opus")]}))
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi", "opus").await).await;

    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "sess-1", "configId": "model", "type": "id", "value": "opus"})]
    );
    assert_eq!(outcome.turn.model.model_id, "opus");
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_already_in_the_model_of_the_turn_is_left_as_it_is() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("opus")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi", "opus").await).await;

    assert!(fake.params("session/set_config_option").is_empty());
    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_the_claude_agent_does_not_offer_is_refused_before_the_thread_is_born() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake_with(json!({"session": {"options": {}}}))
        .expect("session/options")
        .reply(json!({"configOptions": [model_option("default")]}))]);
    let env = Env::with_agent(&server, &fake).await;
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();

    let refused = env
        .runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Oi").with_model(ModelSpec::new("claude-agent", "gpt-5")),
        )
        .await
        .unwrap_err();

    assert!(
        matches!(
            &refused,
            RuntimeError::UnknownModel { provider, model }
                if provider == "claude-agent" && model == "gpt-5"
        ),
        "{refused:?}"
    );
    assert!(refused.is_usage());
    let threads = env
        .other_connection()
        .list_threads(opened.opened.workspace.id, true)
        .unwrap();
    assert!(threads.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_thread_takes_the_title_the_agent_sends() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .update(
            "sess-1",
            json!({"sessionUpdate": "session_info_update", "title": "Corrigir o login"}),
        )
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    assert_eq!(
        events[0],
        TurnEvent::External(ExternalEvent::Title(Some("Corrigir o login".to_owned())))
    );
    let title = env.other_connection().thread(thread).unwrap().title;
    assert_eq!(title.as_deref(), Some("Corrigir o login"));
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_agent_writes_in_the_checkout_reaches_the_mounted_timeline_after_the_turn() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([]);
    let env = Env::with_agent(&server, &fake).await;
    let file = env.project().join("notas.txt");
    fake.script([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .write_file(&file, "feito\n")
        .idle("sess-1", "end_turn")]);

    let handle = start(&env, "Anota", "default").await;
    let thread = handle.thread();
    let (events, _) = finish(handle).await;

    assert_eq!(
        events.last(),
        Some(&TurnEvent::Synced {
            warnings: Vec::new()
        })
    );
    let db = env.other_connection();
    let checkout = db.thread(thread).unwrap().checkout_id;
    let timeline = db.mounted_timeline(checkout).unwrap().unwrap();
    let files = db.timeline_files(timeline.id).unwrap();
    let notes = files
        .iter()
        .find(|entry| entry.path == std::path::Path::new("notas.txt"))
        .expect("o arquivo do agente não entrou na linha do tempo");
    assert_eq!(notes.content, FileContent::Text("feito\n".to_owned()));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_process_that_dies_fails_the_turn_and_keeps_the_partial_reply() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .exit(3)]);
    let env = Env::with_agent(&server, &fake).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    let TurnState::Failed {
        category, message, ..
    } = &outcome.turn.state
    else {
        panic!("o turno não falhou: {:?}", outcome.turn.state);
    };
    assert_eq!(*category, FailureCategory::Unknown);
    assert!(message.contains("saiu"), "{message}");
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        common::conversation(&transcript.turns[0].messages)[1].content,
        [agent_message("msg-1", "Olá")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_without_login_fails_the_turn_with_authentication() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .expect("session/prompt")
        .fail(-32000, "Authentication required")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, outcome) = finish(start(&env, "Oi", "default").await).await;

    assert!(
        matches!(
            &outcome.turn.state,
            TurnState::Failed { category: FailureCategory::Authentication, message, .. }
                if message.contains("Authentication required")
        ),
        "{:?}",
        outcome.turn.state
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_does_not_start_fails_the_turn_of_the_new_thread() {
    let server = TestServer::start().await;
    let missing = tempfile::tempdir().unwrap();
    let env = Env::with_agent_at(&server, Some(missing.path().join("claude-agent-acp"))).await;

    let handle = start(&env, "Oi", "default").await;
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert!(
        matches!(
            &outcome.turn.state,
            TurnState::Failed { category: FailureCategory::Unknown, message, .. }
                if message.contains("claude-agent-acp")
        ),
        "{:?}",
        outcome.turn.state
    );
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(transcript.turns.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_the_turn_stops_the_agent_and_keeps_the_partial_reply() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", "Olá")
        .expect("session/cancel")
        .idle("sess-1", "cancelled")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env, "Oi", "default").await;
    assert_eq!(next(&mut handle).await, Some(chunk("msg-1", "Olá")));
    handle.cancel();
    let thread = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    let transcript = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        common::conversation(&transcript.turns[0].messages)[1].content,
        [agent_message("msg-1", "Olá")]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn the_threads_of_a_runtime_share_one_agent_process() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")
        .new_session("sess-2", &[model_option("default")])
        .accept_prompt()
        .idle("sess-2", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (_, first) = finish(start(&env, "Oi", "default").await).await;
    let (_, second) = finish(start(&env, "Tchau", "default").await).await;

    assert_ne!(first.turn.thread_id, second.turn.thread_id);
    assert!(matches!(second.turn.state, TurnState::Completed { .. }));
    assert_eq!(fake.launched(), 1);
    assert_eq!(fake.params("session/new").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn without_an_executable_the_agent_installed_in_the_instance_runs_the_turn() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent_at(&server, None).await;
    let installs = env.instance().join("agents").join("claude-acp");
    let installed = installs.join("agent-teste");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(
        installed.join("installation.json"),
        json!({
            "agent_id": "claude-acp",
            "distribution": "binary",
            "package": "claude-agent-acp.tar.gz",
            "version": "0.107.0",
            "program": fake.executable(),
        })
        .to_string(),
    )
    .unwrap();
    std::fs::write(installs.join("cached-installation"), "agent-teste").unwrap();
    assert!(
        trama_acp::install::Installer::new(env.instance().join("agents"))
            .current()
            .is_some()
    );

    let (_, outcome) = finish(start(&env, "Oi", "default").await).await;

    assert!(matches!(outcome.turn.state, TurnState::Completed { .. }));
    assert_eq!(fake.launched(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unconfigured_test_agent_fails_locally_without_installing_anything() {
    let server = TestServer::start().await;
    let env = Env::with(&server, common::agent::claude_agent_on).await;
    let (_, outcome) = finish(start(&env, "Oi", "default").await).await;
    let TurnState::Failed { message, .. } = outcome.turn.state else {
        panic!("o agente não configurado deveria falhar");
    };
    assert!(message.contains("agent-not-configured"), "{message}");
    assert!(!env.instance().join("agents").exists());
    assert!(server.requests().is_empty());
}
