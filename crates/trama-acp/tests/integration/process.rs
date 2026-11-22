#![cfg(test)]

//! O processo do agente (G06): ambiente, grupo de processos, stderr, morte e reinício, contra o
//! agente falso.

use crate::common;

use std::collections::BTreeMap;

use common::{
    CHECKOUT, FakeAgent, Script, agent_chunk, agent_message, agent_piece, collect, gone, next,
    open_session, session, start, within,
};
use serde_json::json;
use trama_acp::{CancellationToken, Failure, Outcome, StartReason, TurnEnd, TurnEvent};
use trama_core::{FailureCategory, ThreadId};

#[tokio::test]
async fn the_agent_gets_only_the_given_environment_and_never_the_anthropic_api_key() {
    let fake = FakeAgent::new(Script::new().handshake());
    let command = fake
        .command()
        .env("HOME", "/home/pessoa")
        .env("PATH", "/opt/pessoa/bin:/usr/bin:/bin")
        .env("ANTHROPIC_API_KEY", "sk-ant-teste")
        .env("TRAMA_EXTRA", "sim");

    let _agent = within(trama_acp::Agent::start(command)).await.unwrap();

    let launched = fake.launched();
    assert_eq!(
        launched[0].env,
        BTreeMap::from([
            ("HOME".to_owned(), "/home/pessoa".to_owned()),
            (
                "PATH".to_owned(),
                "/opt/pessoa/bin:/usr/bin:/bin".to_owned()
            ),
            ("TRAMA_EXTRA".to_owned(), "sim".to_owned()),
        ])
    );
}

#[tokio::test]
async fn the_agent_runs_in_a_process_group_of_its_own() {
    let fake = FakeAgent::new(Script::new().handshake());

    let _agent = start(&fake).await;

    let launched = &fake.launched()[0];
    assert_eq!(launched.pgid, i32::try_from(launched.pid).unwrap());
    assert_ne!(launched.pgid, rustix::process::getpgrp().as_raw_pid());
}

#[tokio::test]
async fn one_process_serves_every_thread_with_a_session_for_each() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .new_session("sess-2"),
    );
    let agent = start(&fake).await;
    let (first, second) = (ThreadId::new(), ThreadId::new());

    let one = within(agent.new_session(first, CHECKOUT.as_ref()))
        .await
        .unwrap();
    let other = within(agent.clone().new_session(second, CHECKOUT.as_ref()))
        .await
        .unwrap();

    assert_eq!((one.id(), other.id()), ("sess-1".into(), "sess-2".into()));
    assert_eq!(fake.launched().len(), 1);
    let threads: Vec<_> = fake
        .params("session/new")
        .iter()
        .map(|params| {
            params["_meta"]["claudeCode"]["options"]["env"]["TRAMA_CURRENT_THREAD_ID"].clone()
        })
        .collect();
    assert_eq!(
        threads,
        [json!(first.to_string()), json!(second.to_string())]
    );
}

#[tokio::test]
async fn dropping_the_agent_kills_its_whole_process_group() {
    let fake = FakeAgent::new(
        Script::new()
            .expect("initialize")
            .spawn(&["/bin/sleep", "30"])
            .initialized(),
    );
    let agent = start(&fake).await;
    let [leftover] = fake.spawned()[..] else {
        panic!("o agente falso não subiu o filho: {:?}", fake.spawned());
    };

    drop(agent);

    gone(leftover).await;
}

/// O fim do turno aberto quando o processo do agente sai com o código 3.
const EXITED: &str = "o processo do agente saiu com o código 3 antes de a resposta terminar. \
                      O parcial ficou, e nada foi reenviado.";

#[tokio::test]
async fn an_agent_that_dies_mid_turn_keeps_the_partial_and_takes_its_whole_group_with_it() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Olá"))
            .spawn(&["/bin/sleep", "30"])
            .exit(3),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        events,
        [
            agent_piece("agent-1", "Olá"),
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Failed(Failure::new(FailureCategory::Unknown, EXITED)),
                content: vec![agent_message("agent-1", "Olá")],
            }),
        ]
    );
    gone(fake.spawned()[0]).await;
}

#[tokio::test]
async fn after_the_agent_dies_the_next_use_starts_it_again_with_the_reason() {
    let fake = FakeAgent::relaunching([
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .exit(3),
        Script::new().handshake().new_session("sess-2"),
    ]);
    let (agent, session) = session(&fake).await;
    let first = agent.start_reason();
    collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let stale = session
        .prompt("De novo", CancellationToken::new())
        .unwrap_err();
    let replacement = open_session(&agent).await;

    assert_eq!(first, StartReason::FirstUse);
    assert_eq!(stale, trama_acp::PromptRefusal::Ended);
    assert_eq!(
        stale.to_string(),
        "o processo do agente desta sessão já acabou. Nada foi enviado; abra a sessão de novo para o agente subir outra vez."
    );
    assert_eq!(replacement.id().as_str(), "sess-2");
    assert_eq!(agent.start_reason(), StartReason::AfterFailure);
    assert_eq!(fake.launched().len(), 2);
    assert_eq!(fake.params("session/prompt").len(), 1, "nada foi reenviado");
}

#[tokio::test]
async fn the_end_of_the_agent_stderr_is_kept_for_diagnosis() {
    let noise = "a".repeat(20_000);
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .stderr(&noise)
            .stderr("panic: boom\n")
            .exit(101),
    );
    let (agent, session) = session(&fake).await;

    collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let tail = agent.stderr_tail();
    assert_eq!(tail.len(), 16 * 1024);
    assert!(
        tail.ends_with("aaaapanic: boom\n"),
        "{:?}",
        &tail[tail.len() - 40..]
    );
}

#[tokio::test]
async fn a_restart_ends_the_open_turns_with_the_reason_and_the_next_use_starts_with_it() {
    let fake = FakeAgent::relaunching([
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", agent_chunk("agent-1", "Olá")),
        Script::new().handshake().new_session("sess-2"),
    ]);
    let (agent, session) = session(&fake).await;
    let mut stream = session.prompt("Oi", CancellationToken::new()).unwrap();
    assert_eq!(next(&mut stream).await, Some(agent_piece("agent-1", "Olá")));

    within(agent.restart_after_login()).await.unwrap();
    let events = collect(stream).await;
    let replacement = open_session(&agent).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Failed(Failure::new(
                FailureCategory::Unknown,
                "o Trama reiniciou o agente para ele ler o login novo, o que encerrou esta \
                 resposta. O parcial ficou, e nada foi reenviado."
            )),
            content: vec![agent_message("agent-1", "Olá")],
        })]
    );
    assert_eq!(replacement.id().as_str(), "sess-2");
    assert_eq!(agent.start_reason(), StartReason::SignIn);
}

#[tokio::test]
async fn after_a_restart_the_agent_follows_the_capabilities_of_the_new_process() {
    let fake = FakeAgent::relaunching([
        Script::new().handshake(),
        Script::new()
            .handshake_with(json!({"session": {"delete": {}}}))
            .expect("session/delete")
            .reply(json!({})),
    ]);
    let agent = start(&fake).await;
    within(agent.delete_session(&"sess-1".into()))
        .await
        .unwrap();

    within(agent.restart_after_login()).await.unwrap();
    within(agent.delete_session(&"sess-1".into()))
        .await
        .unwrap();

    assert_eq!(
        fake.params("session/delete"),
        [json!({"sessionId": "sess-1"})],
        "só o processo novo anuncia session.delete"
    );
}
