//! Eventos da sessão entre turnos, observados pelo runtime (G03).
mod common;

use common::{FakeAgent, Script, within};
use serde_json::json;
use trama_acp::{CancellationToken, SessionEvent};
use trama_core::external::ExternalEvent;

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
