//! Os subagentes do Claude Agent pela API do runtime (H11): cada um trabalha numa thread filha
//! ligada à thread mãe, com o transcript dele, e o que ele faz chega em eventos da filha.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::{Env, TestServer, finish};
use serde_json::{Value, json};
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalEvent, ExternalMessage, ExternalToolCall, MessageKind,
    SessionId, SessionMessage, ToolCallStatus,
};
use trama_core::{
    ContentBlock, LeaseOwnerId, ModelRef, Role, StopReason, ThreadId, TurnId, TurnState,
};
use trama_db::SendNowRequest;
use trama_runtime::{ModelSpec, Prompt, TurnEvent, TurnHandle};

async fn start(env: &Env) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text("Revise o diff").with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
}

fn turn() -> Script {
    Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
}

/// Um `subagent_update` da sessão `session` sobre o subagente `child`, com estes campos.
fn subagent(script: Script, session: &str, child: &str, fields: Value) -> Script {
    let mut update = json!({"sessionUpdate": "subagent_update", "sessionId": child});
    update
        .as_object_mut()
        .unwrap()
        .extend(fields.as_object().unwrap().clone());
    script.update(session, update)
}

fn idle() -> Value {
    json!({"state": {"state": "idle", "stopReason": "end_turn"}})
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

/// As threads filhas que os eventos anunciaram, em ordem, com a mãe e o título de cada uma.
fn started(events: &[TurnEvent]) -> Vec<(ThreadId, ThreadId, Option<String>)> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::ChildStarted {
                thread,
                parent,
                title,
            } => Some((*thread, *parent, title.clone())),
            _ => None,
        })
        .collect()
}

/// Os eventos que chegaram para a thread filha `child`, em ordem.
fn child_events(events: &[TurnEvent], child: ThreadId) -> Vec<ExternalEvent> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Child { thread, event } if *thread == child => Some(event.clone()),
            _ => None,
        })
        .collect()
}

const fn completed() -> TurnState {
    TurnState::Completed {
        stop: StopReason::EndTurn,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_works_in_a_child_thread_linked_to_the_parent_with_its_transcript() {
    let server = TestServer::start().await;
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .chunk("child-1", "agent-9", "Revisando")
    .update(
        "child-1",
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call-1",
            "title": "Ler main.rs",
            "status": "completed",
        }),
    );
    let fake = FakeAgent::new([subagent(script, "sess-1", "child-1", idle())
        .chunk("sess-1", "msg-1", "Pronto")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;

    let (events, outcome) = finish(start(&env).await).await;
    env.runtime.wait_titles().await;

    // O turno da filha não é um envio: nenhum pedido de título troca o nome do subagente.
    assert!(server.side_requests().is_empty());
    let parent = outcome.turn.thread_id;
    let [(child, mother, title)] = started(&events).try_into().unwrap();
    assert_eq!(mother, parent);
    assert_eq!(title.as_deref(), Some("Revisor"));
    assert_eq!(
        child_events(&events, child),
        [
            ExternalEvent::MessageChunk {
                kind: MessageKind::Agent,
                message_id: "agent-9".to_owned(),
                content: ExternalContent::Text {
                    text: "Revisando".to_owned()
                },
            },
            ExternalEvent::ToolCall(trama_core::external::ToolCallPatch {
                title: trama_core::external::Patch::Set("Ler main.rs".to_owned()),
                status: trama_core::external::Patch::Set(ToolCallStatus::Completed),
                ..trama_core::external::ToolCallPatch::new("call-1")
            }),
        ]
    );
    assert_eq!(outcome.turn.state, completed());

    let tree = env.runtime.thread_tree(child).await.unwrap();
    assert_eq!(tree.summary.thread.id, parent);
    assert_eq!(tree.summary.parent, None);
    let [branch] = tree.children.as_slice() else {
        panic!("esperava uma filha: {tree:?}");
    };
    assert_eq!(branch.summary.thread.id, child);
    assert_eq!(branch.summary.parent, Some(parent));
    assert_eq!(branch.summary.thread.title.as_deref(), Some("Revisor"));
    assert!(branch.children.is_empty());

    let db = env.other_connection();
    let transcript = db.load_transcript(child).unwrap();
    assert_eq!(
        transcript.thread.checkout_id,
        db.thread(parent).unwrap().checkout_id
    );
    let [record] = transcript.turns.as_slice() else {
        panic!("esperava um turno na filha: {transcript:?}");
    };
    assert_eq!(record.turn.state, completed());
    assert_eq!(record.turn.model, ModelRef::new("claude-agent", "default"));
    let [message] = record.messages.as_slice() else {
        panic!("esperava uma mensagem na filha: {record:?}");
    };
    assert_eq!(message.role, Role::Assistant);
    assert_eq!(
        message.content,
        [
            agent_message("agent-9", "Revisando"),
            ContentBlock::External(ExternalBlock::ToolCall(ExternalToolCall {
                title: Some("Ler main.rs".to_owned()),
                status: ToolCallStatus::Completed,
                ..ExternalToolCall::new("call-1")
            })),
        ]
    );
    let parent_reply = db.load_transcript(parent).unwrap().turns[0].messages[1]
        .content
        .clone();
    assert_eq!(parent_reply[1], agent_message("msg-1", "Pronto"));
}

/// Os turnos gravados na thread: o estado e as mensagens do assistente de cada um.
fn turns(env: &Env, thread: ThreadId) -> Vec<(TurnState, Vec<ContentBlock>)> {
    env.other_connection()
        .load_transcript(thread)
        .unwrap()
        .turns
        .into_iter()
        .map(|record| {
            let content = record
                .messages
                .into_iter()
                .filter(|message| message.role == Role::Assistant)
                .flat_map(|message| message.content)
                .collect();
            (record.turn.state, content)
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_of_a_subagent_gets_its_own_child_and_open_turns_end_with_the_parent() {
    let server = TestServer::start().await;
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    );
    let script = subagent(
        script,
        "child-1",
        "child-2",
        json!({"title": "Neto", "state": {"state": "running"}}),
    )
    .chunk("child-2", "neto-1", "Olhei");
    // O subagente para, e a mãe o põe para trabalhar de novo no mesmo turno.
    let script =
        subagent(script, "sess-1", "child-1", idle()).chunk("child-1", "agent-2", "De novo");
    let fake = FakeAgent::new([script.idle("sess-1", "max_turn_requests")]);
    let env = Env::with_agent(&server, &fake).await;

    let mut subscriber = env.runtime.subscribe();
    let (events, outcome) = finish(start(&env).await).await;

    let root = outcome.turn.thread_id;
    let [
        (child, first_parent, _),
        (grandchild, second_parent, title),
        (again, third_parent, _),
    ] = started(&events).try_into().unwrap();
    assert_eq!((first_parent, second_parent), (root, child));
    assert_eq!(title.as_deref(), Some("Neto"));
    assert_eq!((again, third_parent), (child, root));
    let mut ended = Vec::new();
    while let Ok(event) = subscriber.try_recv() {
        if let trama_runtime::InstanceEvent::TurnEnded { thread, .. } = event {
            ended.push(thread);
        }
    }
    assert_eq!(ended.iter().filter(|&&id| id == child).count(), 2);
    assert_eq!(ended.iter().filter(|&&id| id == grandchild).count(), 1);
    let tree = env.runtime.thread_tree(grandchild).await.unwrap();
    assert_eq!(tree.summary.thread.id, root);
    assert_eq!(tree.children[0].summary.thread.id, child);
    assert_eq!(tree.children[0].children[0].summary.thread.id, grandchild);
    assert_eq!(tree.children[0].children[0].summary.parent, Some(child));

    let limit = TurnState::Completed {
        stop: StopReason::MaxTokens,
    };
    assert_eq!(outcome.turn.state, limit);
    let [(first_state, first), (second_state, second)] = turns(&env, child).try_into().unwrap();
    assert_eq!(first_state, completed());
    assert!(
        matches!(
            first.as_slice(),
            [ContentBlock::External(ExternalBlock::Subagent(subagent))]
                if subagent.session_id.as_str() == "child-2"
                    && subagent.title.as_deref() == Some("Neto")
        ),
        "{first:?}"
    );
    assert_eq!(second_state, limit);
    assert_eq!(second, [agent_message("agent-2", "De novo")]);
    assert_eq!(
        turns(&env, grandchild),
        [(limit, vec![agent_message("neto-1", "Olhei")])]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_that_works_again_in_a_later_turn_writes_to_the_same_child_thread() {
    let server = TestServer::start().await;
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .chunk("child-1", "agent-1", "Primeira")
    .idle("sess-1", "end_turn")
    .accept_prompt()
    .chunk("child-1", "agent-2", "Segunda")
    .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent(&server, &fake).await;
    let (first, outcome) = finish(start(&env).await).await;
    let thread = outcome.turn.thread_id;

    let again = env
        .runtime
        .prompt_thread(thread, Prompt::text("Mais uma vez"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (second, _) = finish(again).await;

    let [(child, _, _)] = started(&first).try_into().unwrap();
    let [(same, parent, title)] = started(&second).try_into().unwrap();
    assert_eq!((same, parent), (child, thread));
    assert_eq!(title.as_deref(), Some("Revisor"));
    assert_eq!(
        turns(&env, child),
        [
            (completed(), vec![agent_message("agent-1", "Primeira")]),
            (completed(), vec![agent_message("agent-2", "Segunda")]),
        ]
    );
    assert_eq!(
        env.runtime
            .thread_tree(thread)
            .await
            .unwrap()
            .children
            .len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn another_connection_sees_the_partial_work_of_a_subagent_before_the_turn_ends() {
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("finish");
    let server = TestServer::start().await;
    let script = subagent(turn(), "sess-1", "child-1", json!({"title": "Revisor"}))
        .chunk("child-1", "agent-1", "Revisando")
        .wait_for_file(&release)
        .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent(&server, &fake).await;
    let other = env.other_connection();

    let mut handle = start(&env).await;
    let child = loop {
        if let Some(TurnEvent::ChildStarted { thread, .. }) = common::next(&mut handle).await {
            break thread;
        }
    };
    let partial = common::eventually(&other, child, |transcript| {
        common::reply(transcript) == Some([agent_message("agent-1", "Revisando")].as_slice())
    });
    std::fs::write(&release, "").unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(partial.turns[0].turn.state, TurnState::Streaming);
    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        turns(&env, child),
        [(completed(), vec![agent_message("agent-1", "Revisando")])]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_turn_that_another_process_closes_does_not_stop_the_turn_of_the_mother() {
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("continue");
    let server = TestServer::start().await;
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .wait_for_file(&release)
    .chunk("child-1", "agent-1", "Revisando")
    .chunk("sess-1", "msg-1", "Pronto")
    .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent(&server, &fake).await;

    let mut handle = start(&env).await;
    let child = loop {
        if let Some(TurnEvent::ChildStarted { thread, .. }) = common::next(&mut handle).await {
            break thread;
        }
    };
    // Outro processo encerra o turno da filha, como quem encontra uma reserva vencida.
    let mut other = env.other_connection();
    let open = other.open_turn(child).unwrap().unwrap();
    let version = other.thread(child).unwrap().mutation_version;
    other
        .close_turn(open.id, None, TurnState::Cancelled, None, version)
        .unwrap();
    std::fs::write(&release, "").unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    let reply = &other.load_transcript(outcome.turn.thread_id).unwrap().turns[0].messages[1];
    assert_eq!(reply.content[1], agent_message("msg-1", "Pronto"));
    assert_eq!(turns(&env, child), [(TurnState::Cancelled, Vec::new())]);
}

async fn leased_env(server: &TestServer, fake: &FakeAgent, renew: std::time::Duration) -> Env {
    let executable = fake.executable().display().to_string();
    Env::with(server, move |options| {
        common::agent::claude_agent_on(options)
            .with_env(move |name| {
                (name == "TRAMA_CLAUDE_ACP_EXECUTABLE").then(|| executable.clone())
            })
            .with_turn_lease(std::time::Duration::from_secs(30), renew)
    })
    .await
}

fn pending_child() -> Script {
    subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"state": {"state": "running"}}),
    )
    .chunk("child-1", "agent-1", "Parcial da filha")
    .request(
        json!(7),
        "session/request_permission",
        json!({
            "sessionId": "sess-1", "title": "Continuar?", "options": []
        }),
    )
    .response(json!(7))
    .idle("sess-1", "end_turn")
}

async fn pending(handle: &mut TurnHandle) -> (ThreadId, trama_runtime::PermissionPrompt) {
    let mut child = None;
    loop {
        match common::next(handle).await.unwrap() {
            TurnEvent::ChildStarted { thread, .. } => child = Some(thread),
            TurnEvent::Permission(request) => return (child.unwrap(), request),
            _ => {}
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_child_keeps_its_reservation_and_queues_a_direct_prompt_after_thirty_seconds() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_child()
        .new_session("sess-2", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-2", "msg-2", "Depois")
        .idle("sess-2", "end_turn")]);
    let env = leased_env(&server, &fake, std::time::Duration::from_millis(20)).await;
    let mut handle = start(&env).await;
    let (child, request) = pending(&mut handle).await;
    let mut db = trama_db::Db::open(&env.runtime.instance().database(), env.clock.clone()).unwrap();
    let turn = db.open_turn(child).unwrap().unwrap();
    let first = db
        .turn_lease(turn.id)
        .unwrap()
        .expect("a filha precisa de reserva");
    assert_eq!(first.owner, env.runtime.lease_owner());
    assert_eq!(
        first.expires_at.as_millis(),
        common::START.as_millis() + 30_000
    );
    common::eventually(&db, child, |transcript| common::reply(transcript).is_some());
    let version = db.thread(child).unwrap().mutation_version;
    env.clock.advance(40_000);
    tokio::time::timeout(common::PATIENCE, async {
        while db.turn_lease(turn.id).unwrap().unwrap().expires_at == first.expires_at {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(
        db.turn_lease(turn.id)
            .unwrap()
            .unwrap()
            .expires_at
            .as_millis(),
        common::START.as_millis() + 70_000
    );
    assert_eq!(db.thread(child).unwrap().mutation_version, version);
    assert_eq!(db.close_expired_turn(child).unwrap(), None);
    let queued = env
        .runtime
        .prompt_thread(child, Prompt::text("Outro prompt"))
        .await
        .unwrap()
        .queued()
        .expect("o turno aberto da filha recebe o prompt na fila");
    assert_eq!(queued.thread_id, child);
    assert_eq!(
        db.open_turn(child).unwrap().map(|open| open.id),
        Some(turn.id)
    );
    request
        .answer(trama_runtime::PermissionAnswer::Dismissed)
        .unwrap();
    let (_, outcome) = finish(handle).await;
    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        turns(&env, child).first(),
        Some(&(
            completed(),
            vec![agent_message("agent-1", "Parcial da filha")]
        ))
    );
    // O prompt que estava na fila da filha abre um turno, que este runtime executa (D15).
    assert_eq!(
        turns(&env, child).last(),
        Some(&(completed(), vec![agent_message("msg-2", "Depois")]))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn children_close_with_the_saved_parent_outcome_after_cancel_send_now_or_recovery() {
    for ending in ["cancel", "send-now", "expired"] {
        let server = TestServer::start().await;
        let fake = FakeAgent::new([pending_child()]);
        let env = leased_env(&server, &fake, std::time::Duration::from_secs(3600)).await;
        let mut handle = start(&env).await;
        let (child, request) = pending(&mut handle).await;
        let thread = handle.thread();
        let mut db = trama_db::Db::open(
            &env.runtime.instance().database(),
            trama_core::FixedClock::at(trama_core::Timestamp::from_millis(
                common::START.as_millis() + 60_000,
            )),
        )
        .unwrap();
        let replacement = match ending {
            "cancel" => {
                handle.cancel();
                None
            }
            "send-now" => {
                let version = db.thread(thread).unwrap().mutation_version;
                let (turn, _) = db
                    .send_now(
                        thread,
                        common::text_blocks("Agora"),
                        ModelRef::new("claude-agent", "default"),
                        version,
                    )
                    .unwrap();
                Some(turn)
            }
            _ => {
                db.close_expired_turn(thread).unwrap().unwrap();
                None
            }
        };
        if ending != "cancel" {
            request
                .answer(trama_runtime::PermissionAnswer::Dismissed)
                .unwrap();
        }
        let (_, outcome) = finish(handle).await;
        if ending == "expired" {
            assert!(matches!(outcome.turn.state, TurnState::Failed { .. }));
        } else {
            assert_eq!(outcome.turn.state, TurnState::Cancelled);
        }
        assert_eq!(
            turns(&env, child),
            [(
                outcome.turn.state,
                vec![agent_message("agent-1", "Parcial da filha")]
            )],
            "{ending}"
        );
        if let Some(replacement) = replacement {
            assert_eq!(db.open_turn(thread).unwrap(), Some(replacement));
        }
    }
}

/// Um enviar agora de outro processo, gravado no banco com o dono dele, para o turno aberto da
/// thread, no relógio dos runtimes: a reserva do executor ainda vale, e ele vê o pedido na
/// renovação.
fn send_now_from_another_process(env: &Env, thread: ThreadId) -> TurnId {
    let mut db = trama_db::Db::open(&env.runtime.instance().database(), env.clock.clone()).unwrap();
    let version = db.thread(thread).unwrap().mutation_version;
    let request = SendNowRequest {
        turn: TurnId::new(),
        owner: LeaseOwnerId::new(),
        model: ModelRef::new("claude-agent", "default"),
        content: common::text_blocks("Agora"),
        environments: None,
        skill: None,
    };
    assert_eq!(
        db.request_send_now(thread, &request, version).unwrap(),
        None,
        "o executor vivo encerra o turno antes do substituto"
    );
    request.turn
}

#[tokio::test(flavor = "multi_thread")]
async fn children_close_cancelled_when_another_process_sends_now_to_the_parent() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_child()]);
    let env = leased_env(&server, &fake, std::time::Duration::from_secs(3600)).await;
    let mut handle = start(&env).await;
    let (child, _request) = pending(&mut handle).await;
    let thread = handle.thread();

    let replacement = send_now_from_another_process(&env, thread);
    let (events, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(
        turns(&env, child),
        [(
            TurnState::Cancelled,
            vec![agent_message("agent-1", "Parcial da filha")]
        )]
    );
    let db = env.other_connection();
    assert_eq!(
        db.open_turn(thread).unwrap().map(|open| open.id),
        Some(replacement)
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event, TurnEvent::NextTurn { .. }))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn children_close_with_the_outcome_of_their_turn_when_the_queue_opens_the_next_one() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_child()
        .accept_prompt()
        .chunk("sess-1", "msg-2", "Depois")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut handle = start(&env).await;
    let (child, request) = pending(&mut handle).await;
    let thread = handle.thread();
    let queued = env
        .runtime
        .prompt_thread(thread, Prompt::text("E depois?"))
        .await
        .unwrap();
    assert!(queued.queued().is_some());

    request
        .answer(trama_runtime::PermissionAnswer::Dismissed)
        .unwrap();
    let (events, outcome) = finish(handle).await;

    let ended = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::NextTurn { ended, .. } => Some(ended.clone()),
            _ => None,
        })
        .expect("a fila abre o próximo turno");
    assert_eq!(ended.state, completed());
    assert_eq!(outcome.turn.state, completed());
    assert_ne!(outcome.turn.id, ended.id);
    assert_eq!(
        turns(&env, child),
        [(
            ended.state,
            vec![agent_message("agent-1", "Parcial da filha")]
        )]
    );
    assert_eq!(
        turns(&env, thread)
            .into_iter()
            .map(|(state, _)| state)
            .collect::<Vec<_>>(),
        [completed(), completed()]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_send_now_to_a_child_thread_does_not_stop_the_parent_turn() {
    let server = TestServer::start().await;
    let fake = FakeAgent::new([pending_child()]);
    let env = leased_env(&server, &fake, std::time::Duration::from_secs(3600)).await;
    let mut handle = start(&env).await;
    let (child, request) = pending(&mut handle).await;
    let thread = handle.thread();

    let replacement = send_now_from_another_process(&env, child);
    request
        .answer(trama_runtime::PermissionAnswer::Dismissed)
        .unwrap();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        turns(&env, thread)
            .into_iter()
            .map(|(state, _)| state)
            .collect::<Vec<_>>(),
        [completed()]
    );
    let db = env.other_connection();
    assert_eq!(
        db.open_turn(child).unwrap().map(|open| open.id),
        Some(replacement)
    );
    assert_eq!(
        turns(&env, child).first(),
        Some(&(
            TurnState::Cancelled,
            vec![agent_message("agent-1", "Parcial da filha")]
        ))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_grandchild_resumes_in_its_original_thread_without_repeating_the_announcements() {
    let server = TestServer::start().await;
    let script = subagent(turn(), "sess-1", "child-1", json!({"title": "Filha"}));
    let script = subagent(script, "child-1", "child-2", json!({"title": "Neta"}))
        .chunk("child-2", "msg-1", "Primeira")
        .idle("sess-1", "end_turn")
        .accept_prompt()
        .chunk("child-2", "msg-2", "Segunda")
        .idle("sess-1", "end_turn");
    let fake = FakeAgent::new([script]);
    let env = Env::with_agent(&server, &fake).await;
    let (first, outcome) = finish(start(&env).await).await;
    let [(child, _, _), (grandchild, _, _)] = started(&first).try_into().unwrap();
    let second = env
        .runtime
        .prompt_thread(outcome.turn.thread_id, Prompt::text("De novo"))
        .await
        .unwrap()
        .started()
        .unwrap();
    let (second, _) = finish(second).await;
    assert_eq!(started(&second), [(grandchild, child, Some("Neta".into()))]);
    let tree = env.runtime.thread_tree(grandchild).await.unwrap();
    assert_eq!(tree.children.len(), 1);
    assert_eq!(tree.children[0].summary.thread.id, child);
    assert_eq!(tree.children[0].children.len(), 1);
    assert_eq!(tree.children[0].children[0].summary.thread.id, grandchild);
    assert_eq!(
        turns(&env, grandchild),
        [
            (completed(), vec![agent_message("msg-1", "Primeira")]),
            (completed(), vec![agent_message("msg-2", "Segunda")]),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prompt_queued_on_a_child_thread_opens_a_turn_the_runtime_executes() {
    let server = TestServer::start().await;
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("release");
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .chunk("child-1", "agent-9", "Revisando")
    .wait_for_file(&release);
    let fake = FakeAgent::new([subagent(script, "sess-1", "child-1", idle())
        .chunk("sess-1", "msg-1", "Pronto")
        .idle("sess-1", "end_turn")
        .new_session("sess-2", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-2", "msg-2", "Resposta direta")
        .idle("sess-2", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut handle = start(&env).await;
    let child = loop {
        match common::next(&mut handle).await {
            Some(TurnEvent::ChildStarted { thread, .. }) => break thread,
            Some(_) => {}
            None => panic!("o turno terminou sem anunciar a filha"),
        }
    };
    // Um prompt direto à filha, com o turno dela aberto, fica na fila (D15); outro processo o manda.
    let other = env.other_runtime(&server, |options| options).await;
    other
        .prompt_thread(child, Prompt::text("Direta"))
        .await
        .unwrap()
        .queued()
        .expect("a filha com turno aberto recebe o prompt na fila");
    std::fs::write(&release, "").unwrap();

    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(fake.launched(), 1);
    let records = env.other_connection().load_transcript(child).unwrap().turns;
    let [first, second] = records.as_slice() else {
        panic!("esperava dois turnos na filha: {records:?}");
    };
    assert_eq!(first.turn.state, completed());
    assert_eq!(second.turn.state, completed());
    assert_eq!(
        second.messages[0].content,
        [ContentBlock::Text {
            text: "Direta".to_owned()
        }]
    );
    assert_eq!(
        second.messages.last().unwrap().content,
        [agent_message("msg-2", "Resposta direta")]
    );
    let prompts = fake.params("session/prompt");
    assert_eq!(prompts.len(), 2, "{prompts:?}");
    let second_prompt = serde_json::to_string(&prompts[1]).unwrap();
    assert!(second_prompt.contains("Direta"), "{second_prompt}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_successor_that_cannot_be_prepared_stays_open_for_the_lease_to_expire() {
    let server = TestServer::start().await;
    let gate = tempfile::tempdir().unwrap();
    let release = gate.path().join("release");
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .wait_for_file(&release);
    let fake = FakeAgent::new([script
        .chunk("sess-1", "msg-1", "Pronto")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent_switch_in_files(&server, &fake).await;
    std::fs::write(
        env.runtime.instance().settings(),
        json!({ "agents": { "claude-agent": { "enabled": true } } }).to_string(),
    )
    .unwrap();
    let mut handle = start(&env).await;
    let child = loop {
        match common::next(&mut handle).await {
            Some(TurnEvent::ChildStarted { thread, .. }) => break thread,
            Some(_) => {}
            None => panic!("o turno terminou sem anunciar a filha"),
        }
    };
    env.runtime
        .prompt_thread(child, Prompt::text("Direta"))
        .await
        .unwrap()
        .queued()
        .expect("a filha com turno aberto recebe o prompt na fila");
    // O Claude Agent desligado no workspace só vale daqui em diante: a preparação do turno da fila
    // recusa o agente desligado (L176), e o turno fica aberto para a reserva vencer.
    let settings = env.project().join(".trama").join("settings.json");
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(
        &settings,
        json!({ "agents": { "claude-agent": { "enabled": false } } }).to_string(),
    )
    .unwrap();
    std::fs::write(&release, "").unwrap();

    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    let open = env.other_connection().open_turn(child).unwrap().unwrap();
    assert_eq!(open.state, TurnState::Pending);
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_subagent_cancels_the_session_of_the_subagent_and_the_parent_goes_on() {
    let server = TestServer::start().await;
    let prompt = json!({
        "sessionUpdate": "session_message",
        "messageId": "task-1",
        "senderSessionId": "sess-1",
        "recipientSessionId": "child-1",
        "content": [{"type": "text", "text": "Revise"}],
    });
    let chunk = json!({
        "sessionUpdate": "session_message_chunk",
        "messageId": "task-1",
        "content": {"type": "text", "text": " o diff"},
    });
    let script = subagent(
        turn(),
        "sess-1",
        "child-1",
        json!({"title": "Revisor", "state": {"state": "running"}}),
    )
    .update("sess-1", prompt.clone())
    .update("sess-1", chunk.clone())
    .update("child-1", prompt)
    .update("child-1", chunk)
    .chunk("child-1", "agent-1", "Revisando")
    .expect("session/cancel");
    let fake = FakeAgent::new([subagent(
        script,
        "sess-1",
        "child-1",
        json!({"state": {"state": "idle", "stopReason": "cancelled"}}),
    )
    .chunk("sess-1", "msg-1", "Pronto")
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let mut handle = start(&env).await;
    let parent = handle.thread();

    let child = loop {
        match common::next(&mut handle).await {
            Some(TurnEvent::ChildStarted { thread, .. }) => break thread,
            Some(_) => {}
            None => panic!("o turno terminou sem anunciar a filha"),
        }
    };
    assert_eq!(
        env.runtime.subagent_parent(child).await.unwrap(),
        Some(parent)
    );
    assert_eq!(
        env.runtime
            .subagent_thread(parent, SessionId::new("child-1"))
            .await
            .unwrap(),
        Some(child)
    );
    assert!(!env.runtime.stop_subagent(parent).await.unwrap());
    assert!(env.runtime.stop_subagent(child).await.unwrap());
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    assert_eq!(
        turns(&env, child),
        [(
            TurnState::Cancelled,
            vec![
                ContentBlock::External(ExternalBlock::SessionMessage(SessionMessage {
                    sender_session_id: Some(SessionId::new("sess-1")),
                    recipient_session_id: Some(SessionId::new("child-1")),
                    content: vec![ExternalContent::Text {
                        text: "Revise o diff".to_owned(),
                    }],
                    ..SessionMessage::new("task-1")
                })),
                agent_message("agent-1", "Revisando"),
            ],
        )]
    );
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "child-1"})]
    );
    assert!(
        !env.runtime.stop_subagent(child).await.unwrap(),
        "no turn of the parent runs to take it"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_can_fail_without_failing_its_parent() {
    let server = TestServer::start().await;
    let script = subagent(turn(), "sess-1", "child-1", json!({"title": "Revisor"}));
    let failed = json!({"state": {"state": "idle", "stopReason": "error"}});
    let fake = FakeAgent::new([subagent(
        subagent(script, "sess-1", "child-1", failed.clone()),
        "sess-1",
        "child-1",
        failed,
    )
    .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    let handle = start(&env).await;
    let parent = handle.thread();
    let (_, outcome) = finish(handle).await;

    assert_eq!(outcome.turn.state, completed());
    let child = env
        .runtime
        .subagent_thread(parent, SessionId::new("child-1"))
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        turns(&env, child).as_slice(),
        [(TurnState::Failed { .. }, _)]
    ));
}
