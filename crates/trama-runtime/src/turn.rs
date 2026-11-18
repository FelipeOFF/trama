//! O que entra num turno e o que sai dele: o prompt, os eventos e o desfecho.

use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use trama_core::{ContentBlock, FailureCategory, ThreadId, Turn, TurnId};
use trama_llm::CancellationToken;

use crate::RuntimeError;

/// O que a pessoa manda a uma thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    content: Vec<ContentBlock>,
}

impl Prompt {
    /// Um prompt com estes blocos.
    pub const fn new(content: Vec<ContentBlock>) -> Self {
        Self { content }
    }

    /// Um prompt só com texto.
    pub fn text(text: impl Into<String>) -> Self {
        Self::new(vec![ContentBlock::Text { text: text.into() }])
    }

    pub(crate) fn into_content(self) -> Vec<ContentBlock> {
        self.content
    }
}

/// O que acontece num turno enquanto ele anda.
///
/// `index` identifica o bloco dentro da resposta: os pedaços com o mesmo índice são do mesmo
/// bloco.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum TurnEvent {
    /// Um pedaço do texto da resposta.
    Text { index: usize, text: String },
    /// Um pedaço do raciocínio do modelo.
    Thinking { index: usize, text: String },
    /// O request falhou com um erro temporário e vai ser refeito do zero depois da espera. O que
    /// chegou desde o início da tentativa foi descartado, e a próxima o substitui (F21).
    Retrying {
        /// Quantas vezes o request já foi refeito, contando esta: 1 na primeira.
        attempt: u32,
        /// Quanto o turno espera antes de refazer o request.
        wait: Duration,
        /// A categoria da falha da tentativa descartada.
        category: FailureCategory,
        /// A mensagem da falha da tentativa descartada.
        message: String,
    },
}

/// Como um turno terminou.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct TurnOutcome {
    /// O turno como ficou gravado: o estado final, o motivo de parada ou a falha e o uso.
    pub turn: Turn,
}

/// Um turno em execução: os eventos dele enquanto anda, o cancelamento e o desfecho.
#[derive(Debug)]
pub struct TurnHandle {
    thread: ThreadId,
    turn: TurnId,
    events: mpsc::UnboundedReceiver<TurnEvent>,
    cancel: CancellationToken,
    task: JoinHandle<Result<TurnOutcome, RuntimeError>>,
}

impl TurnHandle {
    pub(crate) const fn new(
        thread: ThreadId,
        turn: TurnId,
        events: mpsc::UnboundedReceiver<TurnEvent>,
        cancel: CancellationToken,
        task: JoinHandle<Result<TurnOutcome, RuntimeError>>,
    ) -> Self {
        Self {
            thread,
            turn,
            events,
            cancel,
            task,
        }
    }

    /// A thread do turno.
    pub const fn thread(&self) -> ThreadId {
        self.thread
    }

    /// O turno.
    pub const fn turn(&self) -> TurnId {
        self.turn
    }

    /// O próximo evento do turno, ou `None` depois que ele terminou.
    pub async fn next_event(&mut self) -> Option<TurnEvent> {
        self.events.recv().await
    }

    /// Cancela o turno: a resposta para de chegar, o parcial fica gravado e o turno termina
    /// `cancelled`.
    pub fn cancel(&self) {
        self.cancel.cancel();
    }

    /// Espera o turno terminar e devolve o desfecho. Os eventos que ainda não foram lidos são
    /// descartados.
    pub async fn outcome(self) -> Result<TurnOutcome, RuntimeError> {
        self.task.await.map_err(|_| RuntimeError::Stopped)?
    }
}
