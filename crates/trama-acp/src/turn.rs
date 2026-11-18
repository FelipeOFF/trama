//! Os eventos de um turno do agente e o fim dele.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::sync::mpsc;
use trama_core::external::ExternalEvent;
use trama_core::{ContentBlock, FailureCategory, StopReason};

/// Um evento de um turno do agente.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::large_enum_variant,
    reason = "o evento externo é o variante frequente; caixa nele seria uma alocação por evento"
)]
pub enum TurnEvent {
    /// Uma atualização do agente, no formato do Trama (G03).
    External(ExternalEvent),
    /// O fim do turno. É sempre o último evento.
    End(TurnEnd),
}

/// Como o turno terminou, com o que chegou até ali.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TurnEnd {
    pub outcome: Outcome,
    /// Os blocos do turno, com cada evento externo aplicado: o turno inteiro quando ele
    /// conclui, o parcial quando ele é cancelado ou falha.
    pub content: Vec<ContentBlock>,
}

/// Um dos três fins do turno.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// O agente terminou o turno.
    Completed {
        /// Por que o agente parou, como na D14 (G15).
        stop: StopReason,
    },
    /// O turno foi cancelado.
    Cancelled,
    /// O turno falhou.
    Failed(Failure),
}

/// Por que um turno falhou.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    pub category: FailureCategory,
    /// O que deu errado, para a pessoa ler.
    pub message: String,
}

impl Failure {
    pub fn new(category: FailureCategory, message: impl Into<String>) -> Self {
        Failure {
            category,
            message: message.into(),
        }
    }
}

/// Um turno do agente aos pedaços.
///
/// O último item é sempre um [`TurnEvent::End`]; depois dele o stream acaba.
#[derive(Debug)]
pub struct TurnStream {
    pub(crate) events: mpsc::Receiver<TurnEvent>,
}

impl TurnStream {
    /// Um turno que termina antes de começar, sem nada enviado ao agente.
    pub(crate) fn refused(failure: Failure) -> Self {
        let (sender, events) = mpsc::channel(1);
        let end = TurnEvent::End(TurnEnd {
            outcome: Outcome::Failed(failure),
            content: Vec::new(),
        });
        sender
            .try_send(end)
            .expect("the channel has room for the end");
        TurnStream { events }
    }

    /// O próximo evento, ou `None` depois do fim.
    pub async fn next(&mut self) -> Option<TurnEvent> {
        self.events.recv().await
    }
}

impl futures_core::Stream for TurnStream {
    type Item = TurnEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<TurnEvent>> {
        self.events.poll_recv(cx)
    }
}
