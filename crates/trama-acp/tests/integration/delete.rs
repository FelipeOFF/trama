#![cfg(test)]

//! Apagar a thread apaga a sessão dela no agente, quando ele permite (G07).

use crate::common;

use common::{CHECKOUT, FakeAgent, Script, start, within};
use serde_json::json;
use trama_core::ThreadId;

#[tokio::test]
async fn deleting_the_thread_deletes_its_session_when_the_agent_supports_it() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake_with(json!({"session": {"delete": {}}}))
            .expect("session/delete")
            .reply(json!({})),
    );
    let agent = start(&fake).await;

    within(agent.delete_session(&"sess-1".into()))
        .await
        .unwrap();

    assert_eq!(
        fake.params("session/delete"),
        [json!({"sessionId": "sess-1"})]
    );
}

#[tokio::test]
async fn an_agent_that_does_not_delete_sessions_gets_nothing_when_the_thread_is_deleted() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-2"));
    let agent = start(&fake).await;

    within(agent.delete_session(&"sess-1".into()))
        .await
        .unwrap();
    // O que o Trama mandasse antes do `session/new` estaria no registro antes dele.
    within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .unwrap();

    let methods: Vec<_> = fake
        .received()
        .into_iter()
        .map(|message| message["method"].clone())
        .collect();
    assert_eq!(methods, ["initialize", "session/new"]);
}
