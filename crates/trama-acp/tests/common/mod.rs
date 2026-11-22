//! O ambiente comum dos testes do `trama-acp`: o agente falso, o roteiro dele e a leitura do turno
//! até o fim.

// Cada arquivo de teste usa só uma parte deste módulo.
#![allow(dead_code, unused_imports)]

pub mod fake;
pub mod install;
pub mod server;
pub mod xprotect;

use std::time::Duration;

use serde_json::{Value, json};
use trama_acp::{Agent, Deadlines, Session, TurnEvent, TurnStream};
use trama_core::ContentBlock;
use trama_core::ThreadId;
use trama_core::external::{
    ExternalBlock, ExternalContent, ExternalEvent, ExternalMessage, MessageKind,
};

pub use fake::{FakeAgent, Launch, Script};

/// Quanto um teste espera antes de desistir, para um defeito não travar a suíte. O limite só
/// declara a falha e é folgado para a máquina carregada, em que subir um agente pelo login shell
/// passa de 10 s.
pub const PATIENCE: Duration = Duration::from_secs(60);

/// O checkout dos testes que não olham o disco: o agente falso não abre o diretório.
pub const CHECKOUT: &str = "/trama-test/workspace/repo";

/// O `_meta` das sessões da thread no [`CHECKOUT`].
pub fn claude_meta(thread: ThreadId) -> serde_json::Value {
    serde_json::json!({"claudeCode": {"options": {
        "env": {
            "TRAMA_CURRENT_THREAD_ID": thread.to_string(),
            "TRAMA_CLI_INTEGRATION": "acp_agent",
        },
        "extraArgs": {"thinking-display": "summarized"},
        "settings": {"claudeMdExcludes": [
            "/trama-test/workspace/CLAUDE.md",
            "/trama-test/workspace/CLAUDE.local.md",
            "/trama-test/workspace/AGENTS.md",
                    "/trama-test/workspace/AGENT.md",
            "/trama-test/workspace/.claude/CLAUDE.md",
            "/trama-test/CLAUDE.md",
            "/trama-test/CLAUDE.local.md",
            "/trama-test/AGENTS.md",
                    "/trama-test/AGENT.md",
            "/trama-test/.claude/CLAUDE.md",
            "/CLAUDE.md",
            "/CLAUDE.local.md",
            "/AGENTS.md",
                    "/AGENT.md",
            "/.claude/CLAUDE.md",
        ]},
    }}})
}

/// Sobe o agente falso e negocia o ACP.
pub async fn start(fake: &FakeAgent) -> Agent {
    within(Agent::start(fake.command()))
        .await
        .expect("o agente falso não subiu")
}

/// O prazo de produção que o roteiro deixa vencer: curto, para o teste não esperar o de verdade.
pub const EXPIRES: Duration = Duration::from_millis(200);

/// Os dois prazos curtos, para os testes em que o agente não para nem fecha.
pub const SHORT: Deadlines = Deadlines {
    cancel: EXPIRES,
    close: EXPIRES,
};

/// O agente ignora o `session/cancel` (o prazo vence logo) e responde ao `session/close`, que tem
/// a [`PATIENCE`] para chegar.
pub const ANSWERS_THE_CLOSE: Deadlines = Deadlines {
    cancel: EXPIRES,
    close: PATIENCE,
};

/// O agente para depois do `session/cancel`, que tem a [`PATIENCE`] para fazer efeito.
pub const ANSWERS_THE_CANCEL: Deadlines = Deadlines {
    cancel: PATIENCE,
    close: EXPIRES,
};

/// Sobe o agente falso com estes prazos.
pub async fn start_with_deadlines(fake: &FakeAgent, deadlines: Deadlines) -> Agent {
    within(Agent::start_with(fake.command(), deadlines))
        .await
        .expect("o agente falso não subiu")
}

/// Sobe o agente falso com estes prazos e abre uma sessão no [`CHECKOUT`].
pub async fn session_with_deadlines(fake: &FakeAgent, deadlines: Deadlines) -> (Agent, Session) {
    let agent = start_with_deadlines(fake, deadlines).await;
    let session = open_session(&agent).await;
    (agent, session)
}

/// Abre mais uma sessão no [`CHECKOUT`], para uma thread nova.
pub async fn open_session(agent: &Agent) -> Session {
    within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .expect("o agente falso não abriu a sessão")
}

/// Espera o processo `pid` não existir mais.
pub async fn gone(pid: u32) {
    let pid = rustix::process::Pid::from_raw(pid.try_into().unwrap()).unwrap();
    tokio::time::timeout(PATIENCE, async {
        while rustix::process::test_kill_process(pid).is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("o processo continuou vivo");
}

/// Sobe o agente falso e abre uma sessão no [`CHECKOUT`].
pub async fn session(fake: &FakeAgent) -> (Agent, Session) {
    let agent = start(fake).await;
    let session = within(agent.new_session(ThreadId::new(), CHECKOUT.as_ref()))
        .await
        .expect("o agente falso não abriu a sessão");
    (agent, session)
}

/// Lê o turno até ele acabar e devolve todos os eventos, o fim inclusive.
pub async fn collect(stream: TurnStream) -> Vec<TurnEvent> {
    collect_within(stream, PATIENCE).await
}

/// Como [`collect`], com outra paciência.
pub async fn collect_within(mut stream: TurnStream, patience: Duration) -> Vec<TurnEvent> {
    tokio::time::timeout(patience, async move {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event);
        }
        events
    })
    .await
    .expect("o turno não terminou a tempo")
}

/// O próximo evento do turno, sem esperar além da paciência.
pub async fn next(stream: &mut TurnStream) -> Option<TurnEvent> {
    within(stream.next()).await
}

/// Espera até `read` achar o que procura, por no máximo [`PATIENCE`]. Serve para o que o agente
/// falso grava depois de o teste já ter visto o turno.
pub async fn eventually<T>(mut read: impl FnMut() -> Option<T>) -> T {
    within(async {
        loop {
            if let Some(found) = read() {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

/// Espera `future` por no máximo [`PATIENCE`].
pub async fn within<F: Future>(future: F) -> F::Output {
    tokio::time::timeout(PATIENCE, future)
        .await
        .expect("o agente não respondeu a tempo")
}

/// Um `agent_message_chunk` com um pedaço de texto.
pub fn agent_chunk(message_id: &str, text: &str) -> Value {
    json!({
        "sessionUpdate": "agent_message_chunk",
        "messageId": message_id,
        "content": {"type": "text", "text": text},
    })
}

/// O evento de um pedaço de texto do agente.
pub fn agent_piece(message_id: &str, text: &str) -> TurnEvent {
    TurnEvent::External(ExternalEvent::MessageChunk {
        kind: MessageKind::Agent,
        message_id: message_id.to_owned(),
        content: ExternalContent::Text {
            text: text.to_owned(),
        },
    })
}

/// O bloco de uma mensagem de texto do agente.
pub fn agent_message(message_id: &str, text: &str) -> ContentBlock {
    ContentBlock::External(ExternalBlock::Message(ExternalMessage {
        kind: MessageKind::Agent,
        message_id: message_id.to_owned(),
        content: vec![ExternalContent::Text {
            text: text.to_owned(),
        }],
    }))
}
