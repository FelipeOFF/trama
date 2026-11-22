#![cfg(test)]

//! O contrato com o Claude Agent real (`claude-agent-acp`). Desligado por padrão: usa a conta
//! Claude logada no agente.
//!
//! ```sh
//! TRAMA_CLAUDE_ACP_EXECUTABLE=/caminho/absoluto/claude-agent-acp \
//!     cargo test -p trama-acp --test integration -- --ignored claude_real::
//! ```
//!
//! Sem `TRAMA_CLAUDE_ACP_EXECUTABLE`, o teste avisa e passa sem subir o agente. O processo sobe
//! com o ambiente do login shell da pessoa, sem `ANTHROPIC_API_KEY`, e o agente usa a assinatura.

use crate::common;

use std::time::Duration;

use common::collect_within;
use trama_acp::{
    Agent, AgentCommand, CancellationToken, Outcome, TurnEvent, login_shell_environment, user_shell,
};
use trama_core::external::{self, ExternalEvent, MessageKind};
use trama_core::{ContentBlock, StopReason, ThreadId};

#[tokio::test]
#[ignore = "sobe o claude-agent-acp real com a conta Claude; rode com TRAMA_CLAUDE_ACP_EXECUTABLE e --ignored"]
async fn the_claude_agent_answers_a_turn_in_pieces_until_idle() {
    let command = match AgentCommand::from_env() {
        Ok(Some(command)) => command,
        Ok(None) => {
            use std::io::Write as _;
            let _ = writeln!(
                std::io::stderr(),
                "TRAMA_CLAUDE_ACP_EXECUTABLE is not set; skipping the real agent test"
            );
            return;
        }
        Err(error) => panic!("{error}"),
    };
    let environment = login_shell_environment(&user_shell())
        .await
        .expect("o login shell não montou o ambiente");
    let command = command.envs(environment);
    let checkout = tempfile::tempdir().unwrap();
    let checkout = checkout.path().canonicalize().unwrap();

    let agent = Agent::start(command).await.expect("o agente não subiu");
    let session = agent
        .new_session(ThreadId::new(), &checkout)
        .await
        .expect("o agente não abriu a sessão");
    let events = collect_within(
        session
            .prompt(
                "Responda só com a palavra trama, em minúsculas, sem usar tools.",
                CancellationToken::new(),
            )
            .unwrap(),
        Duration::from_secs(180),
    )
    .await;

    let Some(TurnEvent::End(end)) = events.last() else {
        panic!("o turno não terminou com o fim: {events:?}");
    };
    assert_eq!(
        end.outcome,
        Outcome::Completed {
            stop: StopReason::EndTurn
        },
        "{events:?}"
    );
    assert!(
        events.iter().any(|event| matches!(
            event,
            TurnEvent::External(ExternalEvent::MessageChunk {
                kind: MessageKind::Agent,
                ..
            })
        )),
        "a resposta não veio aos pedaços: {events:?}"
    );
    let answer: String = external::as_text(&end.content)
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(answer.to_lowercase().contains("trama"), "{answer:?}");
}
