#![cfg(test)]

//! O agente que só fala o ACP v1 (H35): o Trama oferece o v2 no `initialize`, aceita o v1 quando
//! o agente responde com ele e fala o v1 com um processo novo, contra o agente falso.

use crate::common;

use common::{CHECKOUT, FakeAgent, SHORT, Script, collect, eventually, next, start, within};
use serde_json::{Value, json};
use trama_acp::{
    Agent, CancellationToken, ConfigSetting, ElicitationAnswer, ElicitationMode, Error, Outcome,
    PermissionAnswer, PermissionKind, PermissionOption, PermissionSubject, Prompt, Protocol,
    RequestId, ResourceLink, Session, SessionBinding, SessionSetup, TurnEnd, TurnEvent,
};
use trama_core::external::{
    Command, ConfigCategory, ConfigChoice, ConfigChoices, ConfigGroup, ConfigOption, ConfigValue,
    Diff, DiffChange, ExternalBlock, ExternalContent, ExternalEvent, ExternalMessage,
    ExternalToolCall, MessageKind, Patch, Plan, PlanContent, PlanEntry, PlanPriority, PlanStatus,
    ToolCallLocation, ToolCallPatch, ToolCallSection, ToolCallStatus, ToolKind,
};
use trama_core::{ContentBlock, StopReason, ThreadId};

/// Sobe o agente do v1 como um agente declarado e abre uma sessão no [`CHECKOUT`].
async fn v1_session(fake: &FakeAgent) -> (Agent, Session) {
    let agent = within(Agent::start(fake.declared_command()))
        .await
        .expect("o agente falso não subiu");
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .expect("o agente falso não abriu a sessão");
    (agent, session)
}

/// O roteiro até o prompt do turno: o `initialize` e o `session/new` do v1 e o `session/prompt`
/// como pedido corrente.
fn prompted() -> Script {
    Script::new()
        .handshake_v1()
        .expect("session/new")
        .reply(json!({"sessionId": "s1"}))
        .expect("session/prompt")
}

/// Um pedaço do v1, sem `messageId`.
fn chunk(kind: &str, text: &str) -> Value {
    json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}})
}

fn piece(kind: MessageKind, message_id: &str, text: &str) -> TurnEvent {
    TurnEvent::External(ExternalEvent::MessageChunk {
        kind,
        message_id: message_id.to_owned(),
        content: ExternalContent::Text {
            text: text.to_owned(),
        },
    })
}

fn message(kind: MessageKind, message_id: &str, text: &str) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind,
        message_id: message_id.to_owned(),
        content: vec![ExternalContent::Text {
            text: text.to_owned(),
        }],
    }))
}

fn end(events: &[TurnEvent]) -> &TurnEnd {
    match events.last() {
        Some(TurnEvent::End(end)) => end,
        other => panic!("o turno não terminou: {other:?}"),
    }
}

#[tokio::test]
async fn an_agent_that_answers_with_v1_is_started_again_and_initialized_in_v1() {
    let fake = FakeAgent::v1(Script::new().handshake_v1());

    let agent = start(&fake).await;

    assert_eq!(agent.protocol(), Protocol::V1);
    assert_eq!(agent.version(), "1.5.0");
    let launched = fake.launched();
    assert_eq!(launched.len(), 2);
    common::gone(launched[0].pid).await;
    assert_eq!(fake.received_by(0)[0]["params"]["protocolVersion"], 2);
    assert_eq!(
        fake.received_by(1)[0]["params"],
        json!({
            "protocolVersion": 1,
            "clientInfo": {"name": "trama", "title": "Trama", "version": env!("CARGO_PKG_VERSION")},
            "clientCapabilities": {
                "fs": {"readTextFile": false, "writeTextFile": false},
                "terminal": false,
                "auth": {"terminal": true},
                "elicitation": {"form": {}, "url": {}},
                "plan": {},
                "session": {"compaction": {}, "configOptions": {"boolean": {}}, "notices": {}},
                "subagents": {},
            },
        })
    );
}

#[tokio::test]
async fn an_agent_that_speaks_v2_keeps_a_single_process() {
    let fake = FakeAgent::new(Script::new().handshake());

    let agent = start(&fake).await;

    assert_eq!(agent.protocol(), Protocol::V2);
    assert_eq!(fake.launched().len(), 1);
}

#[tokio::test]
async fn an_agent_that_chooses_the_other_version_on_every_initialize_is_refused() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake_v1(),
        Script::new().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "confuso", "version": "2.0.0"},
            "capabilities": {},
        })),
    ]);

    let refused = within(Agent::start(fake.declared_command()))
        .await
        .unwrap_err();

    assert!(
        matches!(refused, Error::UnsupportedProtocol { selected: 2 }),
        "{refused:?}"
    );
    assert_eq!(fake.launched().len(), 2);
}

#[tokio::test]
async fn an_agent_that_rejects_v1_on_the_restart_comes_back_in_v2() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake_v1(),
        prompted(),
        Script::new().expect("initialize").fail_with_data(
            -32600,
            "unsupported version",
            json!("unsupported ACP protocol version 1; this endpoint only supports ACP protocol version 2"),
        ),
        Script::new().handshake().new_session("s2"),
    ]);
    let agent = within(Agent::start_with(fake.declared_command(), SHORT))
        .await
        .unwrap();
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let stream = session.prompt("Oi", cancel.clone()).unwrap();
    eventually(|| (!fake.params("session/prompt").is_empty()).then_some(())).await;

    cancel.cancel();
    let events = collect(stream).await;
    let again = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(end(&events).outcome, Outcome::Cancelled);
    assert_eq!(agent.protocol(), Protocol::V2);
    assert_eq!(again.id().as_str(), "s2");
    assert_eq!(fake.launched().len(), 4);
    assert_eq!(fake.received_by(2)[0]["params"]["protocolVersion"], 1);
    assert_eq!(fake.received_by(3)[0]["params"]["protocolVersion"], 2);
}

#[tokio::test]
async fn an_agent_that_now_speaks_v2_comes_back_in_v2_when_it_restarts() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake_v1(),
        prompted(),
        Script::new().expect("initialize").reply(json!({
            "protocolVersion": 2,
            "info": {"name": "agy", "version": "2.0.0"},
            "capabilities": {"session": {}},
        })),
        Script::new().handshake().new_session("s2"),
    ]);
    let agent = within(Agent::start_with(fake.declared_command(), SHORT))
        .await
        .unwrap();
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let stream = session.prompt("Oi", cancel.clone()).unwrap();
    eventually(|| (!fake.params("session/prompt").is_empty()).then_some(())).await;

    cancel.cancel();
    let events = collect(stream).await;
    let again = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(end(&events).outcome, Outcome::Cancelled);
    assert_eq!(agent.protocol(), Protocol::V2);
    assert_eq!(again.id().as_str(), "s2");
    assert_eq!(fake.launched().len(), 4);
    assert_eq!(fake.received_by(2)[0]["params"]["protocolVersion"], 1);
    assert_eq!(fake.received_by(3)[0]["params"]["protocolVersion"], 2);
}

#[tokio::test]
async fn a_v1_turn_ends_with_the_prompt_response_and_joins_the_chunks_without_message_ids() {
    let script = prompted()
        .update("s1", chunk("agent_thought_chunk", "Pensando"))
        .update("s1", chunk("agent_message_chunk", "Olá"))
        .update("s1", chunk("agent_message_chunk", ", mundo"))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        fake.params("session/new"),
        [json!({"cwd": CHECKOUT, "mcpServers": []})]
    );
    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "s1", "prompt": [{"type": "text", "text": "Oi"}]})]
    );
    assert_eq!(
        events[..3],
        [
            piece(MessageKind::Thought, "v1-message-1", "Pensando"),
            piece(MessageKind::Agent, "v1-message-2", "Olá"),
            piece(MessageKind::Agent, "v1-message-2", ", mundo"),
        ]
    );
    assert_eq!(
        end(&events),
        &TurnEnd {
            outcome: Outcome::Completed {
                stop: StopReason::EndTurn
            },
            content: vec![
                message(MessageKind::Thought, "v1-message-1", "Pensando"),
                message(MessageKind::Agent, "v1-message-2", "Olá, mundo"),
            ],
        }
    );
}

#[tokio::test]
async fn a_v1_prompt_sends_each_cited_file_as_a_resource_link_after_the_text() {
    let fake = FakeAgent::v1(prompted().stop("end_turn"));
    let (_agent, session) = v1_session(&fake).await;
    let prompt = Prompt::new("Leia [a.md](worktree://c/a.md)").with_links(vec![ResourceLink {
        name: "a.md".to_owned(),
        uri: "file:///projeto/a.md".to_owned(),
    }]);

    collect(session.prompt(prompt, CancellationToken::new()).unwrap()).await;

    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "s1", "prompt": [
            {"type": "text", "text": "Leia [a.md](worktree://c/a.md)"},
            {"type": "resource_link", "name": "a.md", "uri": "file:///projeto/a.md"},
        ]})]
    );
}

#[tokio::test]
async fn each_v1_stop_reason_ends_the_turn_like_the_idle_of_v2() {
    for (wire, outcome) in [
        (
            "max_tokens",
            Outcome::Completed {
                stop: StopReason::MaxTokens,
            },
        ),
        (
            "max_turn_requests",
            Outcome::Completed {
                stop: StopReason::MaxTokens,
            },
        ),
        (
            "refusal",
            Outcome::Completed {
                stop: StopReason::Refusal,
            },
        ),
        ("cancelled", Outcome::Cancelled),
    ] {
        let fake = FakeAgent::v1(prompted().stop(wire));
        let (_agent, session) = v1_session(&fake).await;
        let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;
        assert_eq!(end(&events).outcome, outcome, "{wire}");
    }
}

#[tokio::test]
async fn a_v1_prompt_refused_with_an_error_fails_the_turn_with_it() {
    let fake = FakeAgent::v1(prompted().fail(-32000, "Authentication required"));
    let (_agent, session) = v1_session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        end(&events).outcome,
        Outcome::Failed(trama_acp::Failure::new(
            trama_core::FailureCategory::Authentication,
            "ACP error -32000: Authentication required"
        ))
    );
}

/// Os eventos externos do turno, sem o fim.
fn external(events: &[TurnEvent]) -> Vec<ExternalEvent> {
    events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::External(event) => Some(event.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_v1_tool_call_becomes_the_first_patch_of_the_card_with_each_diff_as_a_change() {
    let script = prompted()
        .update("s1", chunk("agent_message_chunk", "Vou editar"))
        .update(
            "s1",
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "t1",
                "title": "Editar a.txt",
                "kind": "edit",
                "status": "pending",
                "content": [
                    {"type": "diff", "path": "/repo/a.txt", "oldText": "a\nb\n", "newText": "a\nc\n"},
                    {"type": "diff", "path": "/repo/novo.txt", "newText": "oi\n"},
                    {"type": "content", "content": {"type": "text", "text": "feito"}},
                ],
                "locations": [{"path": "/repo/a.txt", "line": 2}],
            }),
        )
        .update(
            "s1",
            json!({"sessionUpdate": "tool_call_update", "toolCallId": "t1", "status": "completed"}),
        )
        .update("s1", chunk("agent_message_chunk", "Pronto"))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let diff = |change, patch: &str| {
        ToolCallSection::Diff(Diff {
            changes: vec![change],
            patch: Some(patch.to_owned()),
        })
    };
    let card = ToolCallPatch {
        title: Patch::Set("Editar a.txt".to_owned()),
        kind: Patch::Set(ToolKind::Edit),
        status: Patch::Set(ToolCallStatus::Pending),
        locations: Patch::Set(vec![ToolCallLocation {
            path: "/repo/a.txt".to_owned(),
            line: Some(2),
        }]),
        sections: Patch::Set(vec![
            diff(
                DiffChange::Modify {
                    path: "/repo/a.txt".to_owned(),
                },
                "--- a/repo/a.txt\n+++ b/repo/a.txt\n@@ -1,2 +1,2 @@\n-a\n-b\n+a\n+c\n",
            ),
            diff(
                DiffChange::Add {
                    path: "/repo/novo.txt".to_owned(),
                },
                "--- /dev/null\n+++ b/repo/novo.txt\n@@ -0,0 +1,1 @@\n+oi\n",
            ),
            ToolCallSection::Content(ExternalContent::Text {
                text: "feito".to_owned(),
            }),
        ]),
        ..ToolCallPatch::new("t1")
    };
    assert_eq!(
        events[..4],
        [
            piece(MessageKind::Agent, "v1-message-1", "Vou editar"),
            TurnEvent::External(ExternalEvent::ToolCall(card)),
            TurnEvent::External(ExternalEvent::ToolCall(ToolCallPatch {
                status: Patch::Set(ToolCallStatus::Completed),
                ..ToolCallPatch::new("t1")
            })),
            piece(MessageKind::Agent, "v1-message-2", "Pronto"),
        ]
    );
    let content = &end(&events).content;
    assert_eq!(content.len(), 3);
    assert!(matches!(
        &content[1],
        ContentBlock::External(ExternalBlock::ToolCall(ExternalToolCall { tool_call_id, status, .. }))
            if tool_call_id.as_str() == "t1" && *status == ToolCallStatus::Completed
    ));
}

#[tokio::test]
async fn a_v1_plan_and_commands_become_the_events_of_v2_and_the_mode_update_is_left_out() {
    let script = prompted()
        .update(
            "s1",
            json!({"sessionUpdate": "plan", "entries": [
                {"content": "Editar", "priority": "high", "status": "completed"},
                {"content": "Testar", "priority": "low", "status": "pending"},
            ]}),
        )
        .update(
            "s1",
            json!({"sessionUpdate": "current_mode_update", "currentModeId": "code"}),
        )
        .update(
            "s1",
            json!({"sessionUpdate": "available_commands_update", "availableCommands": [
                {"name": "web", "description": "Busca na web", "input": {"hint": "o que buscar"}},
                {"name": "init", "description": "Cria o AGENTS.md"},
            ]}),
        )
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let entry = |content: &str, priority, status| PlanEntry {
        content: content.to_owned(),
        priority,
        status,
    };
    let command = |name: &str, description: &str, hint: Option<&str>| Command {
        name: name.to_owned(),
        description: description.to_owned(),
        input_hint: hint.map(str::to_owned),
    };
    assert_eq!(
        external(&events),
        [
            ExternalEvent::Plan(Plan {
                plan_id: "plan".to_owned(),
                content: PlanContent::Items {
                    entries: vec![
                        entry("Editar", PlanPriority::High, PlanStatus::Completed),
                        entry("Testar", PlanPriority::Low, PlanStatus::Pending),
                    ],
                },
            }),
            ExternalEvent::Commands(vec![
                command("web", "Busca na web", Some("o que buscar")),
                command("init", "Cria o AGENTS.md", None),
            ]),
        ]
    );
}

#[tokio::test]
async fn a_v1_permission_request_reaches_the_caller_and_the_choice_goes_back_in_v1() {
    let script = prompted()
        .request(
            json!(7),
            "session/request_permission",
            json!({
                "sessionId": "s1",
                "toolCall": {"toolCallId": "t1", "title": "Rodar ls", "kind": "execute"},
                "options": [
                    {"optionId": "allow", "name": "Permitir", "kind": "allow_once"},
                    {"optionId": "deny", "name": "Negar", "kind": "reject_once"},
                ],
            }),
        )
        .response(json!(7))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();

    let Some(TurnEvent::Permission(request)) = next(&mut stream).await else {
        panic!("esperava o pedido de permissão");
    };
    stream
        .replies()
        .permission(&request.id, PermissionAnswer::Selected("allow".to_owned()))
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(request.id, RequestId::Number(7));
    assert_eq!(request.title, "Rodar ls");
    assert_eq!(
        request.subject,
        Some(PermissionSubject::ToolCall(ToolCallPatch {
            title: Patch::Set("Rodar ls".to_owned()),
            kind: Patch::Set(ToolKind::Execute),
            ..ToolCallPatch::new("t1")
        }))
    );
    assert_eq!(
        request.options,
        [
            PermissionOption {
                option_id: "allow".to_owned(),
                name: "Permitir".to_owned(),
                kind: PermissionKind::AllowOnce,
            },
            PermissionOption {
                option_id: "deny".to_owned(),
                name: "Negar".to_owned(),
                kind: PermissionKind::RejectOnce,
            },
        ]
    );
    assert_eq!(
        fake.answers(&json!(7)),
        [json!({"outcome": {"outcome": "selected", "optionId": "allow"}})]
    );
    assert!(matches!(end(&rest).outcome, Outcome::Completed { .. }));
}

#[tokio::test]
async fn a_v1_permission_request_without_a_title_gets_one_and_dismissal_goes_as_cancelled() {
    let script = prompted()
        .request(
            json!("p"),
            "session/request_permission",
            json!({
                "sessionId": "s1",
                "toolCall": {"toolCallId": "t1"},
                "options": [{"optionId": "allow", "name": "Permitir", "kind": "allow_once"}],
            }),
        )
        .response(json!("p"))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();

    let Some(TurnEvent::Permission(request)) = next(&mut stream).await else {
        panic!("esperava o pedido de permissão");
    };
    stream
        .replies()
        .permission(&request.id, PermissionAnswer::Dismissed)
        .unwrap();
    collect(stream).await;

    assert_eq!(request.title, "O agente pede permissão para uma tool call");
    assert_eq!(
        fake.answers(&json!("p")),
        [json!({"outcome": {"outcome": "cancelled"}})]
    );
}

#[tokio::test]
async fn a_v1_elicitation_reaches_the_caller_and_the_answer_goes_back() {
    let schema = json!({"type": "object", "properties": {"name": {"type": "string"}}});
    let script = prompted()
        .request(
            json!("e"),
            "elicitation/create",
            json!({
                "sessionId": "s1",
                "mode": "form",
                "message": "Seu nome?",
                "requestedSchema": schema,
            }),
        )
        .response(json!("e"))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();

    let Some(TurnEvent::Elicitation(request)) = next(&mut stream).await else {
        panic!("esperava a elicitation");
    };
    stream
        .replies()
        .elicitation(&request.id, ElicitationAnswer::Decline)
        .unwrap();
    collect(stream).await;

    assert_eq!(request.message, "Seu nome?");
    assert_eq!(request.mode, ElicitationMode::Form { schema });
    assert_eq!(fake.answers(&json!("e")), [json!({"action": "decline"})]);
}

#[tokio::test]
async fn cancelling_a_v1_turn_sends_only_session_cancel_and_ends_with_the_agent_answer() {
    let script = prompted().expect("session/cancel").stop("cancelled");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;
    let cancel = CancellationToken::new();
    let stream = session.prompt("Oi", cancel.clone()).unwrap();
    eventually(|| (!fake.params("session/prompt").is_empty()).then_some(())).await;

    cancel.cancel();
    let events = collect(stream).await;

    assert_eq!(end(&events).outcome, Outcome::Cancelled);
    assert_eq!(fake.params("session/cancel"), [json!({"sessionId": "s1"})]);
    assert!(fake.params("$/cancel_request").is_empty());
    assert!(fake.params("session/close").is_empty());
}

#[tokio::test]
async fn a_v1_session_that_does_not_stop_restarts_the_agent_still_in_v1() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake_v1(),
        prompted(),
        Script::new()
            .handshake_v1()
            .expect("session/new")
            .reply(json!({"sessionId": "s2"})),
    ]);
    let agent = within(Agent::start_with(fake.declared_command(), SHORT))
        .await
        .unwrap();
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();
    let cancel = CancellationToken::new();
    let stream = session.prompt("Oi", cancel.clone()).unwrap();
    eventually(|| (!fake.params("session/prompt").is_empty()).then_some(())).await;

    cancel.cancel();
    let events = collect(stream).await;
    let again = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!(end(&events).outcome, Outcome::Cancelled);
    assert!(fake.params("session/close").is_empty());
    assert_eq!(again.id().as_str(), "s2");
    assert_eq!(fake.launched().len(), 3);
    assert_eq!(fake.received_by(2)[0]["params"]["protocolVersion"], 1);
}

fn models(current: &str) -> Value {
    json!({
        "id": "model", "name": "Modelo", "category": "model", "type": "select",
        "currentValue": current,
        "options": [
            {"group": "gemini", "name": "Gemini", "options": [
                {"value": "flash", "name": "Flash"},
                {"value": "pro", "name": "Pro"},
            ]},
        ],
    })
}

fn model_option(current: &str) -> ConfigOption {
    let choice = |value: &str, name: &str| ConfigChoice {
        value: value.to_owned(),
        name: name.to_owned(),
        description: None,
    };
    ConfigOption {
        config_id: "model".to_owned(),
        name: "Modelo".to_owned(),
        description: None,
        category: Some(ConfigCategory::Model),
        value: ConfigValue::Select {
            current_value: current.to_owned(),
            choices: ConfigChoices::Grouped(vec![ConfigGroup {
                group_id: "gemini".to_owned(),
                name: "Gemini".to_owned(),
                choices: vec![choice("flash", "Flash"), choice("pro", "Pro")],
            }]),
        },
    }
}

#[tokio::test]
async fn v1_config_options_come_with_the_session_and_are_set_with_the_v1_request() {
    let script = Script::new()
        .handshake_v1()
        .expect("session/new")
        .reply(json!({"sessionId": "s1", "configOptions": [models("flash")]}))
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [models("pro")]}))
        .expect("session/prompt")
        .update(
            "s1",
            json!({"sessionUpdate": "config_option_update", "configOptions": [models("flash")]}),
        )
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT)
        .config("model", ConfigSetting::Select("pro".to_owned()));

    let session = within(agent.open_session(&setup)).await.unwrap();
    let opened = session.config_options();
    collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert!(fake.params("session/options").is_empty());
    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "s1", "configId": "model", "value": "pro"})]
    );
    assert_eq!(opened, [model_option("pro")]);
    assert_eq!(session.config_options(), [model_option("flash")]);
    assert!(session.config_rejections().is_empty());
}

#[tokio::test]
async fn reopening_a_thread_on_a_v1_agent_opens_a_new_session_that_gets_the_whole_transcript() {
    let script = Script::new()
        .handshake_v1()
        .expect("session/new")
        .reply(json!({"sessionId": "s2"}));
    let fake = FakeAgent::v1(script);
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT);
    let binding = SessionBinding {
        session_id: "s1".into(),
        cwd: CHECKOUT.into(),
        cursor: Some(trama_core::TurnId::new()),
    };

    let session = within(agent.resume_session(&setup, &binding))
        .await
        .unwrap();

    assert!(fake.params("session/resume").is_empty());
    assert_eq!(session.id().as_str(), "s2");
    assert_eq!(session.binding().cursor, None);
}

#[tokio::test]
async fn what_only_exists_in_v2_is_refused_or_skipped_without_reaching_a_v1_agent() {
    let fake = FakeAgent::v1(
        Script::new()
            .handshake_v1()
            .expect("session/new")
            .reply(json!({"sessionId": "s1"})),
    );
    let (agent, session) = v1_session(&fake).await;

    let terminal = session.cancel_terminal(&"term-1".into()).await.unwrap_err();
    let tool = session.cancel_tool_call(&"t1".into()).await.unwrap_err();

    assert_eq!(
        terminal.to_string(),
        "o agente fala o ACP v1, que não tem o `terminal/cancel`"
    );
    assert!(matches!(
        tool,
        Error::NotInV1 {
            method: "tool_call/cancel"
        }
    ));
    assert_eq!(
        within(agent.session_options(CHECKOUT.as_ref()))
            .await
            .unwrap(),
        None
    );
    within(agent.delete_session(&"s1".into())).await.unwrap();
    assert!(agent.auth_methods().is_empty());
    assert!(!agent.can_sign_out());
    assert_eq!(
        within(agent.auth_status()).await.unwrap(),
        trama_acp::AuthStatus::UNKNOWN
    );
    for method in [
        "terminal/cancel",
        "tool_call/cancel",
        "session/options",
        "session/delete",
    ] {
        assert!(fake.params(method).is_empty(), "{method}");
    }
}

#[tokio::test]
async fn a_v1_subagent_session_reaches_the_turn_as_a_child() {
    let script = prompted()
        .update(
            "s1",
            json!({"sessionUpdate": "subagent_update", "sessionId": "c1", "title": "Revisor"}),
        )
        .update("c1", chunk("agent_message_chunk", "Revisando"))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert!(
        events.contains(&TurnEvent::Child {
            session_id: "c1".into(),
            event: ExternalEvent::MessageChunk {
                kind: MessageKind::Agent,
                message_id: "v1-message-1".to_owned(),
                content: ExternalContent::Text {
                    text: "Revisando".to_owned()
                },
            },
        }),
        "{events:?}"
    );
}

#[tokio::test]
async fn a_v1_agent_without_its_info_has_no_version() {
    let fake = FakeAgent::v1(
        Script::new()
            .expect("initialize")
            .reply(json!({"protocolVersion": 1, "agentCapabilities": {}})),
    );

    let agent = within(Agent::start(fake.declared_command())).await.unwrap();

    assert_eq!(agent.protocol(), Protocol::V1);
    assert_eq!(agent.version(), "");
}

#[tokio::test]
async fn a_v1_url_elicitation_and_its_completion_reach_the_turn() {
    let script = prompted()
        .request(
            json!("u"),
            "elicitation/create",
            json!({
                "sessionId": "s1",
                "mode": "url",
                "elicitationId": "login-1",
                "url": "https://example.com/login",
                "message": "Entre na conta",
            }),
        )
        .response(json!("u"))
        .notify("elicitation/complete", json!({"elicitationId": "login-1"}))
        .stop("end_turn");
    let fake = FakeAgent::v1(script);
    let (_agent, session) = v1_session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();

    let Some(TurnEvent::Elicitation(request)) = next(&mut stream).await else {
        panic!("esperava a elicitation");
    };
    stream
        .replies()
        .elicitation(&request.id, ElicitationAnswer::Accept(None))
        .unwrap();
    let rest = collect(stream).await;

    assert_eq!(
        request.mode,
        ElicitationMode::Url {
            elicitation_id: "login-1".to_owned(),
            url: "https://example.com/login".to_owned(),
        }
    );
    assert!(rest.contains(&TurnEvent::ElicitationComplete {
        elicitation_id: "login-1".to_owned()
    }));
}

#[tokio::test]
async fn a_v1_boolean_option_is_set_and_an_unknown_choice_is_refused_when_the_session_opens() {
    let toggle = |current: bool| json!({"id": "fast", "name": "Rápido", "type": "boolean", "currentValue": current});
    let script = Script::new()
        .handshake_v1()
        .expect("session/new")
        .reply(json!({"sessionId": "s1", "configOptions": [toggle(false)]}))
        .expect("session/set_config_option")
        .reply(json!({"configOptions": [toggle(true)]}));
    let fake = FakeAgent::v1(script);
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();
    let setup = SessionSetup::new(ThreadId::new(), CHECKOUT)
        .config("model", ConfigSetting::Select("pro".to_owned()))
        .config("fast", ConfigSetting::Boolean(true));

    let session = within(agent.open_session(&setup)).await.unwrap();

    assert_eq!(
        fake.params("session/set_config_option"),
        [json!({"sessionId": "s1", "configId": "fast", "type": "boolean", "value": true})]
    );
    assert_eq!(
        session.config_options()[0].value,
        ConfigValue::Boolean {
            current_value: true
        }
    );
    assert!(matches!(
        session.config_rejections(),
        [Error::UnknownConfigOption { config_id }] if config_id == "model"
    ));
}

/// The `initialize` answer of `kimi acp` 2.9.1 to the v1 `initialize` (#237): one terminal login
/// with `args` and the older `_meta.terminal-auth`, and `auth.logout` without `auth/status`.
fn kimi_handshake() -> Script {
    Script::new().expect("initialize").reply(json!({
        "protocolVersion": 1,
        "agentInfo": {"name": "Kimi Code", "version": "2.9.1"},
        "agentCapabilities": {"auth": {"logout": {}}},
        "authMethods": [{
            "id": "login",
            "type": "terminal",
            "name": "Login with Kimi account",
            "args": ["--login"],
            "_meta": {"terminal-auth": {"command": "kimi", "args": ["login"]}},
        }],
    }))
}

#[tokio::test]
async fn the_terminal_login_a_v1_agent_announces_is_kept_with_its_args() {
    let fake = FakeAgent::relaunching([kimi_handshake(), kimi_handshake()]);
    let agent = within(Agent::start(fake.declared_command())).await.unwrap();

    assert_eq!(agent.protocol(), Protocol::V1);
    assert_eq!(
        agent.auth_methods(),
        [trama_acp::AuthMethod {
            id: "login".to_owned(),
            name: "Login with Kimi account".to_owned(),
            description: None,
            kind: trama_acp::AuthMethodKind::Terminal,
        }]
    );
    let login = agent.terminal_login("login").unwrap();
    let mut expected = fake.declared_command().args;
    expected.push("--login".into());
    assert_eq!(login.args, expected);
    assert!(
        !agent.can_sign_out(),
        "the Trama does not sign a v1 agent out"
    );
}
