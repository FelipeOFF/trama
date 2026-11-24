//! A redaction do stream (J17) pela API do runtime: o texto e o raciocínio do provider, e as
//! mensagens e os cards de tool call de um agente ACP, saem redigidos antes do evento ao
//! consumidor e do banco, inclusive com o segredo partido entre dois pedaços. O raciocínio
//! assinado volta ao provider intacto, e o parcial de um turno cancelado ou com falha não guarda
//! prefixo do segredo.

// Asserções e preparação de fixtures devem falhar imediatamente no teste.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::print_stderr)]

use crate::common;

use common::agent::{FakeAgent, Script, model_option};
use common::anthropic::{block_start, block_stop, delta, error_event, message_end, message_start};
use common::{Ending, Env, Reply, TestServer, finish, next, reply, streamed_text};
use serde_json::json;
use trama_core::external::{ExternalContent, ExternalEvent, ToolCallSection};
use trama_core::{ContentBlock, ThreadId, TurnState};
use trama_runtime::secrets::SecretName;
use trama_runtime::{ModelSpec, Prompt, TurnEvent, TurnHandle};

const VALUE: &str = "valor-do-cofre-0123456789";
const MARKER: &str = "[redacted:API_TOKEN]";

/// Um token do GitHub sintético, montado por partes.
fn github() -> String {
    ["ghp_", "aB3dE5fG7hJ9kL1mN3pQ5rS7tU9vW1xY3zA5"].concat()
}

async fn keep(env: &Env) {
    env.runtime
        .secrets()
        .set(&"API_TOKEN".parse::<SecretName>().unwrap(), VALUE)
        .await
        .unwrap();
}

/// Se o texto traz algum pedaço de quatro caracteres do valor ou do token. Os ids, UUIDs
/// aleatórios, saem antes da busca: um deles pode trazer `1234` ou `e-01` por acaso.
fn leaks(text: &str) -> bool {
    let uuid =
        regex::Regex::new("[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}").unwrap();
    let text = uuid.replace_all(text, "<id>");
    let token = github();
    // Um pedaço só de dígitos hexadecimais e hífens, como `0123` ou `e-01`, pode aparecer por
    // acaso num número dos eventos, como um horário ou uma contagem, e fica de fora.
    [VALUE, token.as_str()].iter().any(|secret| {
        secret
            .as_bytes()
            .windows(4)
            .filter(|part| {
                part.iter()
                    .any(|byte| !byte.is_ascii_hexdigit() && *byte != b'-')
            })
            .any(|part| text.contains(std::str::from_utf8(part).unwrap()))
    })
}

fn transcript(env: &Env, thread: ThreadId) -> String {
    format!(
        "{:?}",
        env.other_connection().load_transcript(thread).unwrap()
    )
}

/// Um bloco de texto da Messages API com um delta por pedaço.
fn text_deltas(index: usize, pieces: &[&str]) -> String {
    let mut body = block_start(index, json!({ "type": "text", "text": "" }));
    for piece in pieces {
        body += &delta(index, json!({ "type": "text_delta", "text": piece }));
    }
    body
}

#[tokio::test(flavor = "multi_thread")]
async fn a_secret_split_between_two_deltas_reaches_the_consumer_as_one_marker() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    let token = github();
    let (head, tail) = VALUE.split_at(9);
    let (token_head, token_tail) = token.split_at(6);
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &block_start(
                0,
                json!({ "type": "thinking", "thinking": "", "signature": "" }),
            )
            + &delta(
                0,
                json!({ "type": "thinking_delta", "thinking": format!("penso em {head}") }),
            )
            + &delta(
                0,
                json!({ "type": "thinking_delta", "thinking": format!("{tail} agora") }),
            )
            + &delta(
                0,
                json!({ "type": "signature_delta", "signature": "assinatura" }),
            )
            + &block_stop(0)
            + &text_deltas(
                1,
                &[
                    &format!("Use {head}"),
                    &format!("{tail} e {token_head}"),
                    &format!("{token_tail} aqui."),
                ],
            )
            + &block_stop(1)
            + &message_end("end_turn", 5),
    ));

    let (events, outcome) = finish(env.start("Oi").await).await;

    for event in &events {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    assert_eq!(
        streamed_text(&events),
        format!("Use {MARKER} e [redacted:github-token] aqui.")
    );
    let thinking: String = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Thinking { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(thinking, format!("penso em {MARKER} agora"));
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(kept.contains(&format!("Use {MARKER} e")), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_signed_reasoning_goes_back_to_the_provider_as_it_came() {
    let server = TestServer::start().await;
    let env = Env::new(&server).await;
    keep(&env).await;
    let thought = format!("o token é {VALUE}");
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &block_start(
                0,
                json!({ "type": "thinking", "thinking": "", "signature": "" }),
            )
            + &delta(0, json!({ "type": "thinking_delta", "thinking": thought }))
            + &delta(
                0,
                json!({ "type": "signature_delta", "signature": "assinatura" }),
            )
            + &block_stop(0)
            + &common::tool_use_block(1, "toolu_1", "list_directory", &json!({ "path": "." }))
            + &message_end("tool_use", 5),
    ));
    server.reply(Reply::sse(
        message_start("msg_2", 10) + &text_deltas(0, &["Pronto."]) + &message_end("end_turn", 1),
    ));

    let (events, _) = finish(env.start("Pense").await).await;

    assert!(
        events.contains(&TurnEvent::Thinking {
            index: 0,
            text: format!("o token é {MARKER}"),
        }),
        "{events:?}"
    );
    let second = common::without_checkout_path(&server.requests().last().unwrap().json());
    let block = &second["messages"][1]["content"][0];
    assert_eq!(block["thinking"], thought.as_str());
    assert_eq!(block["signature"], "assinatura");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_cancelled_turn_keeps_no_start_of_the_secret_in_its_partial() {
    let server = TestServer::start().await;
    let (head, _) = VALUE.split_at(12);
    server.reply(
        Reply::sse(
            message_start("msg_1", 10) + &text_deltas(0, &["Olá. ", &format!("Fim {head}")]),
        )
        .ending(Ending::Hang),
    );
    let env = Env::new(&server).await;
    keep(&env).await;

    let mut handle = env.start("Oi").await;
    let thread = handle.thread();
    let mut shown = String::new();
    while !shown.contains("Fim") {
        if let Some(TurnEvent::Text { text, .. }) = next(&mut handle).await {
            shown.push_str(&text);
        }
    }
    handle.cancel();
    let (events, outcome) = finish(handle).await;

    shown.push_str(&streamed_text(&events));
    assert_eq!(outcome.turn.state, TurnState::Cancelled);
    assert_eq!(shown, format!("Olá. Fim {MARKER}"));
    let kept = env.other_connection().load_transcript(thread).unwrap();
    assert_eq!(
        reply(&kept),
        Some(
            [ContentBlock::Text {
                text: format!("Olá. Fim {MARKER}")
            }]
            .as_slice()
        )
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_turn_keeps_no_start_of_the_secret_in_its_partial() {
    let server = TestServer::start().await;
    let (head, _) = VALUE.split_at(12);
    server.reply(Reply::sse(
        message_start("msg_1", 10)
            + &text_deltas(0, &[&format!("Fim {head}")])
            + &error_event("invalid_request_error", "deu errado"),
    ));
    let env = Env::new(&server).await;
    keep(&env).await;

    let (events, outcome) = finish(env.start("Oi").await).await;

    assert!(
        matches!(outcome.turn.state, TurnState::Failed { .. }),
        "{outcome:?}"
    );
    assert_eq!(streamed_text(&events), format!("Fim {MARKER}"));
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(!kept.contains(head), "{kept}");
    assert!(kept.contains(&format!("Fim {MARKER}")), "{kept}");
}

/// Abre o projeto e começa uma thread no Claude Agent falso.
async fn start_agent(env: &Env, prompt: &str) -> TurnHandle {
    let opened = env.runtime.open_workspace(env.project()).await.unwrap();
    env.runtime
        .start_thread(
            opened.opened.checkout.id,
            Prompt::text(prompt).with_model(ModelSpec::new("claude-agent", "default")),
        )
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn an_acp_agent_shows_and_keeps_its_messages_and_tool_cards_redacted() {
    let server = TestServer::start().await;
    let (head, tail) = VALUE.split_at(9);
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .chunk("sess-1", "msg-1", &format!("Vi {head}"))
        .chunk("sess-1", "msg-1", &format!("{tail} no arquivo -"))
        .update(
            "sess-1",
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "title": format!("cat {VALUE}"),
                "kind": "execute",
                "status": "in_progress",
                "rawInput": { "command": format!("echo {VALUE}") },
                "content": [{ "type": "content", "content": { "type": "text", "text": VALUE } }],
            }),
        )
        .update(
            "sess-1",
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call-1",
                "status": "completed",
                "rawOutput": { "stdout": format!("token={VALUE}") },
            }),
        )
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env).await;

    let (events, outcome) = finish(start_agent(&env, "Leia").await).await;

    for event in &events {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    let message: String = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::External(ExternalEvent::MessageChunk {
                content: trama_core::external::ExternalContent::Text { text },
                ..
            }) => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(message, format!("Vi {MARKER} no arquivo -"));
    let card = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::External(ExternalEvent::ToolCall(patch)) => Some(patch),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        card.title,
        trama_core::external::Patch::Set(format!("cat {MARKER}"))
    );
    assert!(matches!(
        &card.sections,
        trama_core::external::Patch::Set(sections)
            if matches!(&sections[..], [ToolCallSection::Content(content)] if format!("{content:?}").contains(MARKER))
    ));
    let kept = transcript(&env, outcome.turn.thread_id);
    assert!(!leaks(&kept), "{kept}");
    assert!(
        kept.contains(&format!("Vi {MARKER} no arquivo -")),
        "{kept}"
    );
    assert!(kept.contains(&format!("token={MARKER}")), "{kept}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_subagent_message_split_between_two_notifications_comes_out_as_one_marker() {
    let server = TestServer::start().await;
    let (head, tail) = VALUE.split_at(9);
    let fake = FakeAgent::new([Script::handshake()
        .new_session("sess-1", &[model_option("default")])
        .accept_prompt()
        .update(
            "sess-1",
            json!({
                "sessionUpdate": "subagent_update",
                "sessionId": "child-1",
                "title": "Filho",
                "state": { "state": "running" },
            }),
        )
        .chunk("child-1", "msg-9", &format!("Vi {head}"))
        .chunk("child-1", "msg-9", &format!("{tail} aqui"))
        .update(
            "sess-1",
            json!({
                "sessionUpdate": "subagent_update",
                "sessionId": "child-1",
                "state": { "state": "idle", "stopReason": "end_turn" },
            }),
        )
        .chunk("sess-1", "msg-1", "Pronto")
        .idle("sess-1", "end_turn")]);
    let env = Env::with_agent(&server, &fake).await;
    keep(&env).await;

    let (events, _outcome) = finish(start_agent(&env, "Leia").await).await;

    for event in &events {
        assert!(!leaks(&format!("{event:?}")), "{event:?}");
    }
    let child = events
        .iter()
        .find_map(|event| match event {
            TurnEvent::ChildStarted { thread, .. } => Some(*thread),
            _ => None,
        })
        .unwrap();
    let message: String = events
        .iter()
        .filter_map(|event| match event {
            TurnEvent::Child {
                thread,
                event:
                    ExternalEvent::MessageChunk {
                        content: ExternalContent::Text { text },
                        ..
                    },
            } if *thread == child => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(message, format!("Vi {MARKER} aqui"));
    let kept = transcript(&env, child);
    assert!(!leaks(&kept), "{kept}");
    assert!(kept.contains(&format!("Vi {MARKER} aqui")), "{kept}");
}
