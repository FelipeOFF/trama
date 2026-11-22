#![cfg(test)]

//! Um turno do agente: o prompt, os eventos externos aos pedaços e o fim no `idle`.

use crate::common;

use common::{FakeAgent, Script, collect, next, session};
use serde_json::{Value, json};
use trama_acp::{CancellationToken, Failure, Outcome, TurnEnd, TurnEvent};
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalEvent, ExternalMessage, MessageKind,
};
use trama_core::{ContentBlock, FailureCategory, StopReason};

/// Um `*_message_chunk` com um pedaço de texto.
fn chunk(update: &str, message_id: &str, text: &str) -> Value {
    json!({
        "sessionUpdate": update,
        "messageId": message_id,
        "content": {"type": "text", "text": text},
    })
}

fn text(text: &str) -> ExternalContent {
    ExternalContent::Text {
        text: text.to_owned(),
    }
}

fn piece(kind: MessageKind, message_id: &str, content: &str) -> TurnEvent {
    TurnEvent::External(ExternalEvent::MessageChunk {
        kind,
        message_id: message_id.to_owned(),
        content: text(content),
    })
}

fn message(kind: MessageKind, message_id: &str, content: Vec<ExternalContent>) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind,
        message_id: message_id.to_owned(),
        content,
    }))
}

#[tokio::test]
async fn the_prompt_goes_to_the_session_and_messages_and_thought_arrive_in_pieces_until_idle() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .update(
                "sess-1",
                json!({
                    "sessionUpdate": "user_message",
                    "messageId": "user-1",
                    "content": [{"type": "text", "text": "Oi"}],
                }),
            )
            .running("sess-1")
            .update(
                "sess-1",
                chunk("agent_thought_chunk", "thought-1", "Pensando"),
            )
            .update("sess-1", chunk("agent_message_chunk", "agent-1", "Olá"))
            .update("sess-1", chunk("agent_message_chunk", "agent-1", ", mundo"))
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "sess-1", "prompt": [{"type": "text", "text": "Oi"}]})]
    );
    assert_eq!(
        events,
        [
            TurnEvent::External(ExternalEvent::Message {
                kind: MessageKind::User,
                message_id: "user-1".to_owned(),
                content: vec![text("Oi")],
            }),
            piece(MessageKind::Thought, "thought-1", "Pensando"),
            piece(MessageKind::Agent, "agent-1", "Olá"),
            piece(MessageKind::Agent, "agent-1", ", mundo"),
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![
                    message(MessageKind::User, "user-1", vec![text("Oi")]),
                    message(MessageKind::Thought, "thought-1", vec![text("Pensando")]),
                    message(MessageKind::Agent, "agent-1", vec![text("Olá, mundo")]),
                ],
            }),
        ]
    );
}

#[tokio::test]
async fn the_stop_reason_of_the_idle_becomes_the_end_of_the_turn() {
    let cases = [
        (
            Some("end_turn"),
            Outcome::Completed {
                stop: StopReason::EndTurn,
            },
        ),
        (
            Some("max_tokens"),
            Outcome::Completed {
                stop: StopReason::MaxTokens,
            },
        ),
        (
            Some("refusal"),
            Outcome::Completed {
                stop: StopReason::Refusal,
            },
        ),
        (
            Some("max_turn_requests"),
            Outcome::Completed {
                stop: StopReason::MaxTokens,
            },
        ),
        (Some("cancelled"), Outcome::Cancelled),
        (
            None,
            Outcome::Completed {
                stop: StopReason::EndTurn,
            },
        ),
    ];
    let mut script = Script::new().handshake().new_session("sess-1");
    for (index, (stop_reason, _)) in cases.iter().enumerate() {
        script = script
            .accept_prompt(&format!("user-{index}"))
            .running("sess-1")
            .idle("sess-1", *stop_reason);
    }
    let fake = FakeAgent::new(script);
    let (_agent, session) = session(&fake).await;

    for (stop_reason, expected) in cases {
        let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

        assert_eq!(
            events,
            [TurnEvent::End(TurnEnd {
                outcome: expected,
                content: vec![]
            })],
            "stopReason {stop_reason:?}"
        );
    }
}

#[tokio::test]
async fn an_idle_that_arrives_before_the_prompt_is_accepted_does_not_end_the_turn() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("session/prompt")
            // O estado da sessão antes do prompt, como o agente manda depois do `session/new`.
            .idle("sess-1", None)
            .reply(json!({"messageId": "user-1"}))
            .running("sess-1")
            .update("sess-1", chunk("agent_message_chunk", "agent-1", "Olá"))
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        events,
        [
            piece(MessageKind::Agent, "agent-1", "Olá"),
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![message(MessageKind::Agent, "agent-1", vec![text("Olá")])],
            }),
        ]
    );
}

#[tokio::test]
async fn a_whole_message_keeps_each_kind_of_content_and_skips_the_unknown_ones() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update(
                "sess-1",
                json!({
                    "sessionUpdate": "agent_message",
                    "messageId": "agent-1",
                    "content": [
                        {"type": "text", "text": "Veja"},
                        {"type": "image", "mimeType": "image/png", "data": "aW1n", "uri": "file:///a.png"},
                        {"type": "audio", "mimeType": "audio/wav", "data": "c29t"},
                        {"type": "hologram", "data": "?"},
                        {
                            "type": "resource_link",
                            "uri": "file:///notas.md",
                            "name": "notas.md",
                            "title": "Notas",
                            "description": "As notas do projeto",
                            "mimeType": "text/markdown",
                            "size": 42,
                        },
                        {"type": "resource", "resource": {"uri": "file:///a.txt", "mimeType": "text/plain", "text": "oi"}},
                        {"type": "resource", "resource": {"uri": "file:///a.bin", "blob": "AAE="}},
                    ],
                }),
            )
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        events[0],
        TurnEvent::External(ExternalEvent::Message {
            kind: MessageKind::Agent,
            message_id: "agent-1".to_owned(),
            content: vec![
                text("Veja"),
                ExternalContent::Image {
                    mime_type: "image/png".to_owned(),
                    data: "aW1n".to_owned(),
                    uri: Some("file:///a.png".to_owned()),
                },
                ExternalContent::Audio {
                    mime_type: "audio/wav".to_owned(),
                    data: "c29t".to_owned(),
                },
                ExternalContent::ResourceLink {
                    uri: "file:///notas.md".to_owned(),
                    name: "notas.md".to_owned(),
                    title: Some("Notas".to_owned()),
                    description: Some("As notas do projeto".to_owned()),
                    mime_type: Some("text/markdown".to_owned()),
                    size: Some(42),
                },
                ExternalContent::TextResource {
                    uri: "file:///a.txt".to_owned(),
                    mime_type: Some("text/plain".to_owned()),
                    text: "oi".to_owned(),
                },
                ExternalContent::BlobResource {
                    uri: "file:///a.bin".to_owned(),
                    mime_type: None,
                    blob: "AAE=".to_owned(),
                },
            ],
        })
    );
}

#[tokio::test]
async fn cancelling_sends_session_cancel_and_the_turn_ends_cancelled_with_the_partial() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", chunk("agent_message_chunk", "agent-1", "Olá"))
            .expect("session/cancel")
            .idle("sess-1", Some("cancelled")),
    );
    let (_agent, session) = session(&fake).await;
    let cancel = CancellationToken::new();
    let mut stream = session.prompt("Oi", cancel.clone()).unwrap();

    assert_eq!(
        next(&mut stream).await,
        Some(piece(MessageKind::Agent, "agent-1", "Olá"))
    );
    cancel.cancel();
    let events = collect(stream).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Cancelled,
            content: vec![message(MessageKind::Agent, "agent-1", vec![text("Olá")])],
        })]
    );
    assert_eq!(
        fake.params("session/cancel"),
        [json!({"sessionId": "sess-1"})]
    );
}

#[tokio::test]
async fn an_agent_that_dies_mid_turn_ends_the_turn_with_the_partial() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .running("sess-1")
            .update("sess-1", chunk("agent_message_chunk", "agent-1", "Olá"))
            .exit(3),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    let [first, TurnEvent::End(end)] = &events[..] else {
        panic!("o turno não terminou depois do pedaço: {events:?}");
    };
    assert_eq!(*first, piece(MessageKind::Agent, "agent-1", "Olá"));
    assert!(matches!(end.outcome, Outcome::Failed(_)), "{end:?}");
    assert_eq!(
        end.content,
        [message(MessageKind::Agent, "agent-1", vec![text("Olá")])]
    );
}

#[tokio::test]
async fn an_agent_that_dies_before_accepting_the_prompt_ends_the_turn_with_how_it_exited() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .expect("session/prompt")
            .exit(3),
    );
    let (_agent, session) = session(&fake).await;

    let events = collect(session.prompt("Oi", CancellationToken::new()).unwrap()).await;

    assert_eq!(
        events,
        [TurnEvent::End(TurnEnd {
            outcome: Outcome::Failed(Failure::new(
                FailureCategory::Unknown,
                "o processo do agente saiu com o código 3 antes de a resposta terminar. O \
                 parcial ficou, e nada foi reenviado."
            )),
            content: vec![],
        })]
    );
}

#[tokio::test]
async fn the_stream_trait_delivers_the_partial_and_the_end_then_closes() {
    use futures_core::Stream as _;
    use std::pin::Pin;

    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .update("sess-1", chunk("agent_message_chunk", "agent-1", "Olá"))
            .idle("sess-1", Some("end_turn")),
    );
    let (_agent, session) = session(&fake).await;
    let mut stream = session
        .prompt(String::from("Oi"), CancellationToken::new())
        .unwrap();
    let events = common::within(async {
        let mut events = Vec::new();
        while let Some(event) = std::future::poll_fn(|cx| Pin::new(&mut stream).poll_next(cx)).await
        {
            events.push(event);
        }
        events
    })
    .await;
    assert_eq!(
        events,
        [
            common::agent_piece("agent-1", "Olá"),
            TurnEvent::End(TurnEnd {
                outcome: Outcome::Completed {
                    stop: StopReason::EndTurn
                },
                content: vec![common::agent_message("agent-1", "Olá")],
            }),
        ]
    );
    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId":"sess-1", "prompt":[{"type":"text", "text":"Oi"}]})]
    );
}
