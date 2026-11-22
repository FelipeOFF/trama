#![cfg(test)]

//! Reabrir a thread: o `session/resume` da sessão guardada, a troca da sessão que se perdeu e o
//! handoff do transcript que o agente ainda não viu (G07).

use crate::common;

use common::{CHECKOUT, FakeAgent, Script, claude_meta, collect, session, start, within};
use serde_json::json;
use trama_acp::{CancellationToken, Prompt, SessionBinding, SessionSetup};
use trama_core::external::{ExternalBlock, ExternalContent, ExternalMessage, MessageKind};
use trama_core::{ContentBlock, Message, MessageId, Reasoning, Role, ThreadId, Timestamp, TurnId};

fn message(
    thread: ThreadId,
    turn: TurnId,
    seq: u32,
    role: Role,
    content: Vec<ContentBlock>,
) -> Message {
    Message {
        id: MessageId::new(),
        thread_id: thread,
        turn_id: turn,
        seq,
        role,
        content,
        created_at: Timestamp::from_millis(0),
    }
}

fn text(text: &str) -> ContentBlock {
    ContentBlock::Text {
        text: text.to_owned(),
    }
}

#[tokio::test]
async fn reopening_the_thread_resumes_its_session_in_the_checkout_without_replay() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .expect("session/resume")
            .reply(json!({})),
    );
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };

    let session = within(agent.resume_session(&SessionSetup::new(thread, CHECKOUT), &binding))
        .await
        .unwrap();

    assert_eq!(session.id().as_str(), "sess-1");
    assert_eq!(
        fake.params("session/resume"),
        [json!({
            "sessionId": "sess-1",
            "cwd": "/trama-test/workspace/repo",
            "_meta": claude_meta(thread),
        })]
    );
}

#[tokio::test]
async fn a_session_the_agent_no_longer_has_is_replaced_and_the_next_prompt_hands_off_the_transcript()
 {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .expect("session/resume")
            .fail(-32002, "Session not found")
            .new_session("sess-2")
            .accept_prompt("user-1")
            .idle("sess-2", Some("end_turn")),
    );
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let earlier = TurnId::new();
    let transcript = [
        message(thread, earlier, 0, Role::User, vec![text("Lê o main.rs")]),
        message(
            thread,
            earlier,
            1,
            Role::Assistant,
            vec![
                ContentBlock::Thinking(Reasoning::Plain {
                    thinking: "Preciso ler o arquivo".to_owned(),
                }),
                text("Vou ler."),
                ContentBlock::ToolUse {
                    id: "tool-1".to_owned(),
                    name: "read_file".to_owned(),
                    input: json!({"path": "main.rs"}),
                },
            ],
        ),
        message(
            thread,
            earlier,
            2,
            Role::User,
            vec![ContentBlock::ToolResult {
                tool_use_id: "tool-1".to_owned(),
                content: "fn main() {}".to_owned(),
                is_error: false,
            }],
        ),
        message(
            thread,
            earlier,
            3,
            Role::Assistant,
            vec![text("Só tem um main vazio.")],
        ),
    ];
    // A sessão perdida já tinha visto o turno, mas a nova não viu nada.
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: Some(earlier),
    };

    let session = within(agent.resume_session(&SessionSetup::new(thread, CHECKOUT), &binding))
        .await
        .unwrap();
    let prompt = Prompt::new("E agora?").in_turn(TurnId::new(), &transcript);
    collect(session.prompt(prompt, CancellationToken::new()).unwrap()).await;

    assert_eq!(session.id().as_str(), "sess-2");
    assert_eq!(
        fake.params("session/new"),
        [json!({"cwd": "/trama-test/workspace/repo", "_meta": claude_meta(thread)})]
    );
    let history = "<trama-thread-history>
This session continues a Trama thread whose earlier conversation it hasn't seen. \
The transcript below is that conversation, for context only: its assistant messages may come \
from other agents or models.

<transcript>
[user]
Lê o main.rs

[assistant]
Vou ler.
[tool] read_file {\"path\":\"main.rs\"}
<tool_result>
fn main() {}
</tool_result>

[assistant]
Só tem um main vazio.
</transcript>
</trama-thread-history>";
    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "sess-2", "prompt": [
            {"type": "text", "text": history},
            {"type": "text", "text": "E agora?"},
        ]})]
    );
}

#[tokio::test]
async fn the_session_exposes_its_id_its_checkout_and_the_last_turn_the_agent_accepted() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .new_session("sess-1")
            .accept_prompt("user-1")
            .idle("sess-1", Some("end_turn"))
            .expect("session/prompt")
            .fail(-32603, "Internal error"),
    );
    let (_agent, session) = session(&fake).await;
    let unseen = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: None,
    };
    assert_eq!(session.binding(), unseen);

    let accepted = TurnId::new();
    collect(
        session
            .prompt(
                Prompt::new("Oi").in_turn(accepted, &[]),
                CancellationToken::new(),
            )
            .unwrap(),
    )
    .await;
    let after_accepted = session.binding();
    collect(
        session
            .prompt(
                Prompt::new("De novo").in_turn(TurnId::new(), &[]),
                CancellationToken::new(),
            )
            .unwrap(),
    )
    .await;

    assert_eq!(
        after_accepted,
        SessionBinding {
            cursor: Some(accepted),
            ..unseen
        }
    );
    // O agente recusou o segundo prompt: a sessão não viu esse turno.
    assert_eq!(session.binding(), after_accepted);
}

#[tokio::test]
async fn a_session_whose_checkout_is_no_longer_attached_is_replaced_without_resuming_it() {
    let fake = FakeAgent::new(Script::new().handshake().new_session("sess-2"));
    let agent = start(&fake).await;
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: "/trama-test/old-workspace/repo".into(),
        cursor: Some(TurnId::new()),
    };

    let session =
        within(agent.resume_session(&SessionSetup::new(ThreadId::new(), CHECKOUT), &binding))
            .await
            .unwrap();

    let methods: Vec<_> = fake
        .received()
        .into_iter()
        .map(|message| message["method"].clone())
        .collect();
    assert_eq!(methods, ["initialize", "session/new"]);
    assert_eq!(
        fake.params("session/new")[0]["cwd"],
        "/trama-test/workspace/repo"
    );
    assert_eq!(
        session.binding(),
        SessionBinding {
            session_id: "sess-2".into(),
            cwd: CHECKOUT.into(),
            cursor: None,
        }
    );
}

#[tokio::test]
async fn a_resumed_session_receives_only_the_turns_that_came_after_its_cursor() {
    let fake = FakeAgent::new(
        Script::new()
            .handshake()
            .expect("session/resume")
            .reply(json!({}))
            .accept_prompt("user-3")
            .idle("sess-1", Some("end_turn")),
    );
    let agent = start(&fake).await;
    let thread = ThreadId::new();
    let (by_the_agent, by_a_provider) = (TurnId::new(), TurnId::new());
    let transcript = [
        message(thread, by_the_agent, 0, Role::User, vec![text("Oi")]),
        message(
            thread,
            by_the_agent,
            1,
            Role::Assistant,
            vec![ContentBlock::External(ExternalBlock::Message(
                ExternalMessage {
                    kind: MessageKind::Agent,
                    message_id: "agent-1".to_owned(),
                    content: vec![ExternalContent::Text {
                        text: "Olá".to_owned(),
                    }],
                },
            ))],
        ),
        message(
            thread,
            by_a_provider,
            0,
            Role::User,
            vec![text("Resume o projeto")],
        ),
        message(
            thread,
            by_a_provider,
            1,
            Role::Assistant,
            vec![text("É um app de notas.")],
        ),
    ];
    let binding = SessionBinding {
        session_id: "sess-1".into(),
        cwd: CHECKOUT.into(),
        cursor: Some(by_the_agent),
    };

    let session = within(agent.resume_session(&SessionSetup::new(thread, CHECKOUT), &binding))
        .await
        .unwrap();
    let turn = TurnId::new();
    collect(
        session
            .prompt(
                Prompt::new("E o próximo passo?").in_turn(turn, &transcript),
                CancellationToken::new(),
            )
            .unwrap(),
    )
    .await;

    let history = "<trama-thread-history>
This session continues a Trama thread whose earlier conversation it hasn't seen. \
The transcript below is that conversation, for context only: its assistant messages may come \
from other agents or models.

<transcript>
[user]
Resume o projeto

[assistant]
É um app de notas.
</transcript>
</trama-thread-history>";
    assert_eq!(
        fake.params("session/prompt"),
        [json!({"sessionId": "sess-1", "prompt": [
            {"type": "text", "text": history},
            {"type": "text", "text": "E o próximo passo?"},
        ]})]
    );
    assert_eq!(session.binding().cursor, Some(turn));
}
