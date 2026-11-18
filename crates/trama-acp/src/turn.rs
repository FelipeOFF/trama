//! Os eventos de um turno do agente e o fim dele.

use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::sync::mpsc;
use trama_core::external::ExternalEvent;
use trama_core::{ContentBlock, FailureCategory, StopReason};

use crate::requests::Pending;
use crate::{ElicitationRequest, PermissionRequest, Replies, RequestId};

/// Um evento de um turno do agente.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TurnEvent {
    /// Uma atualização do agente, no formato do Trama (G03).
    External(ExternalEvent),
    /// Uma atualização na sessão de um subagente, para a thread filha dele (G10). O subagente
    /// foi anunciado antes por um [`ExternalEvent::Subagent`], no turno ou num subagente dele, e
    /// os eventos dele não entram nos blocos do turno.
    Child {
        /// A sessão do subagente.
        session_id: String,
        event: ExternalEvent,
    },
    /// Um pedido de permissão do agente, que espera a resposta por [`TurnStream::replies`] (G12).
    Permission(PermissionRequest),
    /// Uma pergunta estruturada do agente, que espera a resposta por [`TurnStream::replies`]
    /// (G13).
    Elicitation(ElicitationRequest),
    /// O agente avisou que a página de uma elicitation em url terminou.
    ElicitationComplete { elicitation_id: String },
    /// O agente desistiu de um pedido antes da resposta. Quem chama não responde mais a ele.
    Withdrawn(RequestId),
    /// O fim do turno. É sempre o último evento. Os pedidos que ainda esperavam resposta foram
    /// interrompidos.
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
    pub(crate) replies: Replies,
}

impl TurnStream {
    /// Um turno que termina antes de começar, sem nada enviado ao agente nem pedido dele.
    pub(crate) fn refused(failure: Failure) -> Self {
        let (sender, events) = mpsc::channel(1);
        let end = TurnEvent::End(TurnEnd {
            outcome: Outcome::Failed(failure),
            content: Vec::new(),
        });
        sender
            .try_send(end)
            .expect("the channel has room for the end");
        TurnStream {
            events,
            replies: Replies {
                pending: Pending::default(),
            },
        }
    }

    /// Quem responde aos pedidos do agente neste turno.
    pub fn replies(&self) -> Replies {
        self.replies.clone()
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
