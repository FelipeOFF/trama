#![cfg(test)]

//! Eventos da sessão entre turnos, observados pelo runtime (G03).
use crate::common;

use common::{FakeAgent, Script, within};
use serde_json::json;
use trama_acp::{CancellationToken, SessionEvent};
use trama_core::external::{ExternalEvent, Patch};

#[tokio::test]
async fn the_latest_title_survives_turn_boundaries_and_process_exit() {
    let title = |value| json!({"sessionUpdate": "session_info_update", "title": value});
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .update("sess-1", title(json!("Antes")))
            .accept_prompt("user-1")
            .update("sess-1", title(json!("Durante")))
            .idle("sess-1", Some("end_turn"))
            .update("sess-1", title(json!("Depois")))
            .update("sess-1", json!({"sessionUpdate": "session_info_update"}))
            .expect("terminal/cancel")
            .reply(json!({}))
            .update("sess-1", title(serde_json::Value::Null))
            .exit(0),
    );
    let (_agent, session) = common::session(&fake).await;
    let mut titles = session.titles();
    common::eventually(|| (*titles.borrow() == Patch::Set("Antes".into())).then_some(())).await;
    common::collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;
    common::eventually(|| (*titles.borrow() == Patch::Set("Depois".into())).then_some(())).await;
    within(session.cancel_terminal(&"continue".into()))
        .await
        .unwrap();
    within(async { while titles.changed().await.is_ok() {} }).await;
    assert_eq!(*titles.borrow(), Patch::Cleared);
    assert_eq!(*session.titles().borrow(), Patch::Cleared);
}

#[tokio::test]
async fn updates_antes_e_depois_do_turno_chegam_no_canal_da_sessao() {
    let title = |name: &str| json!({"sessionUpdate": "session_info_update", "title": name});
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .update("sess-1", title("Antes"))
            .accept_prompt("user-1")
            .idle("sess-1", Some("end_turn"))
            .update("sess-1", title("Depois")),
    );
    let (_agent, session) = common::session(&fake).await;
    let mut events = session.events().unwrap();
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::External(ExternalEvent::Title(Some(ref title)))) if title == "Antes")
    );
    common::collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::External(ExternalEvent::Title(Some(ref title)))) if title == "Depois")
    );
}

#[tokio::test]
async fn dropping_a_child_session_returns_its_updates_to_the_parent_listener() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("parent")
            .expect("terminal/cancel")
            .reply(json!({}))
            .update(
                "parent",
                json!({"sessionUpdate": "subagent_update", "sessionId": "child"}),
            )
            .new_session("child")
            .expect("terminal/cancel")
            .reply(json!({}))
            .update(
                "child",
                json!({"sessionUpdate": "session_info_update", "title": "Continuando"}),
            ),
    );
    let (agent, parent) = common::session(&fake).await;
    let mut events = parent.events().unwrap();
    within(parent.cancel_terminal(&"announce".into()))
        .await
        .unwrap();
    assert!(matches!(
        within(events.next()).await,
        Some(SessionEvent::External(ExternalEvent::Subagent(_)))
    ));

    let child = common::open_session(&agent).await;
    assert_eq!(child.id().as_str(), "child");
    drop(child);
    within(parent.cancel_terminal(&"report".into()))
        .await
        .unwrap();
    assert_eq!(
        within(events.next()).await,
        Some(SessionEvent::Child {
            session_id: "child".into(),
            event: ExternalEvent::Title(Some("Continuando".to_owned())),
        })
    );
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test]
async fn pedidos_fora_de_turno_chegam_ao_runtime_e_so_sem_ouvinte_sao_cancelados() {
    use trama_acp::{ElicitationAnswer, PermissionAnswer};
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("terminal/cancel")
            .reply(json!({}))
            .request(
                json!(1),
                "session/request_permission",
                json!({
                    "sessionId": "sess-1", "title": "Continuar?",
                    "options": [{"optionId": "sim", "name": "Sim", "kind": "allow_once"}],
                }),
            )
            .response(json!(1))
            .request(
                json!(2),
                "elicitation/create",
                json!({
                    "sessionId": "sess-1", "mode": "url", "elicitationId": "el-1",
                    "url": "https://example.com", "message": "Abra a página",
                }),
            )
            .response(json!(2))
            .notify("elicitation/complete", json!({"elicitationId": "el-1"}))
            .expect("terminal/cancel")
            .reply(json!({}))
            .request(
                json!(3),
                "session/request_permission",
                json!({
                    "sessionId": "sess-1", "title": "Sem ouvinte", "options": [],
                }),
            )
            .response(json!(3)),
    );
    let (_agent, session) = common::session(&fake).await;
    let mut events = session.events().unwrap();
    let replies = events.replies();
    within(session.cancel_terminal(&"inicio".into()))
        .await
        .unwrap();
    let Some(SessionEvent::Permission(request)) = within(events.next()).await else {
        panic!("esperava permissão fora de turno")
    };
    replies
        .permission(&request.id, PermissionAnswer::Selected("sim".into()))
        .unwrap();
    let Some(SessionEvent::Elicitation(request)) = within(events.next()).await else {
        panic!("esperava elicitation fora de turno")
    };
    replies
        .elicitation(&request.id, ElicitationAnswer::Accept(None))
        .unwrap();
    assert_eq!(
        within(events.next()).await,
        Some(SessionEvent::ElicitationComplete {
            elicitation_id: "el-1".into()
        })
    );
    assert_eq!(
        fake.answers(&json!(1)),
        [json!({"outcome": {"outcome": "selected", "optionId": "sim"}})]
    );
    assert_eq!(fake.answers(&json!(2)), [json!({"action": "accept"})]);
    drop(events);
    within(session.cancel_terminal(&"fim".into()))
        .await
        .unwrap();
    let answers = common::eventually(|| {
        let answers = fake.answers(&json!(3));
        (!answers.is_empty()).then_some(answers)
    })
    .await;
    assert_eq!(answers, [json!({"outcome": {"outcome": "cancelled"}})]);
    assert!(fake.params("session/prompt").is_empty());
}

#[tokio::test]
async fn background_comandos_config_e_subagentes_sao_entregues_sem_prompt() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-1")
        .update("sess-1", json!({"sessionUpdate": "available_commands_update", "availableCommands": [{"type": "command", "name": "revisar", "description": "Revisa"}]}))
        .update("sess-1", json!({"sessionUpdate": "config_option_update", "configOptions": [{"configId": "pensar", "name": "Pensamento", "type": "boolean", "currentValue": true}]}))
        .update("sess-1", json!({"sessionUpdate": "state_update", "state": "running", "background": [{"type": "terminal", "terminalId": "term-1"}]}))
        .update("sess-1", json!({"sessionUpdate": "subagent_update", "sessionId": "child-1", "title": "Filha"}))
        .update("child-1", json!({"sessionUpdate": "session_info_update", "title": "Trabalhando"})));
    let (_agent, session) = common::session(&fake).await;
    let mut events = session.events().unwrap();
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::External(ExternalEvent::Commands(commands))) if commands[0].name == "revisar")
    );
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::External(ExternalEvent::ConfigOptions(options))) if options[0].config_id == "pensar")
    );
    assert_eq!(session.config_options()[0].config_id, "pensar");
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::External(ExternalEvent::Background(work))) if work.len() == 1)
    );
    assert!(matches!(
        within(events.next()).await,
        Some(SessionEvent::External(ExternalEvent::Subagent(_)))
    ));
    assert!(
        matches!(within(events.next()).await, Some(SessionEvent::Child { ref session_id, .. }) if session_id.as_str() == "child-1")
    );
    assert!(fake.params("session/prompt").is_empty());
}
