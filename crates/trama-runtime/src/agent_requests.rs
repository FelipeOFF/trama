//! Os pedidos do agente externo no meio do turno: permissão (G12) e elicitation (G13).
//!
//! Cada pedido chega a quem lê o turno num [`crate::TurnEvent`], com o jeito de respondê-lo. Não
//! há política automática: um pedido que ninguém responde vai ao agente como `cancelled` quando o
//! último clone dele sai de cena, e o turno segue.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use trama_acp::{
    ElicitationAnswer, ElicitationRequest, PermissionAnswer, PermissionRequest, Replies,
    ReplyError, RequestId,
};
use trama_llm::CancellationToken;

/// Um pedido de permissão do agente, à espera da escolha de quem lê o turno.
#[derive(Debug, Clone)]
pub struct PermissionPrompt {
    request: PermissionRequest,
    pending: Arc<Pending>,
}

impl PermissionPrompt {
    pub(crate) fn new(request: PermissionRequest, replies: Replies) -> Self {
        let pending = Pending::new(request.id.clone(), replies, Kind::Permission);
        Self { request, pending }
    }

    /// O pedido, com as opções que o agente oferece.
    pub const fn request(&self) -> &PermissionRequest {
        &self.request
    }

    /// Se esta ocorrência do pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.pending.replies.is_pending(&self.request.id)
    }

    /// What fires when the request gets its answer, from any clone.
    pub(crate) fn answered(&self) -> CancellationToken {
        self.pending.settled.clone()
    }

    /// Responde ao agente. Uma opção que ele não ofereceu é recusada, e o pedido segue aberto.
    pub fn answer(&self, answer: PermissionAnswer) -> Result<(), ReplyError> {
        self.pending
            .answered(self.pending.replies.permission(&self.request.id, answer))
    }
}

impl PartialEq for PermissionPrompt {
    fn eq(&self, other: &Self) -> bool {
        self.request == other.request
    }
}

impl Eq for PermissionPrompt {}

/// Uma pergunta do agente, à espera da resposta de quem lê o turno.
#[derive(Debug, Clone)]
pub struct ElicitationPrompt {
    request: ElicitationRequest,
    pending: Arc<Pending>,
}

impl ElicitationPrompt {
    pub(crate) fn new(request: ElicitationRequest, replies: Replies) -> Self {
        let pending = Pending::new(request.id.clone(), replies, Kind::Elicitation);
        Self { request, pending }
    }

    /// A pergunta: um formulário ou uma página.
    pub const fn request(&self) -> &ElicitationRequest {
        &self.request
    }

    /// Se esta ocorrência do pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.pending.replies.is_pending(&self.request.id)
    }

    /// What fires when the question gets its answer, from any clone.
    pub(crate) fn answered(&self) -> CancellationToken {
        self.pending.settled.clone()
    }

    /// Responde ao agente.
    pub fn answer(&self, answer: ElicitationAnswer) -> Result<(), ReplyError> {
        self.pending
            .answered(self.pending.replies.elicitation(&self.request.id, answer))
    }
}

impl PartialEq for ElicitationPrompt {
    fn eq(&self, other: &Self) -> bool {
        self.request == other.request
    }
}

impl Eq for ElicitationPrompt {}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Permission,
    Elicitation,
}

/// O pedido aberto, dividido entre os clones; o último que sai responde `cancelled` se ninguém
/// respondeu.
#[derive(Debug)]
struct Pending {
    id: RequestId,
    replies: Replies,
    kind: Kind,
    answered: AtomicBool,
    /// Fires on the answer, for the runtime that keeps the request open (#138).
    settled: CancellationToken,
}

impl Pending {
    fn new(id: RequestId, replies: Replies, kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            id,
            replies,
            kind,
            answered: AtomicBool::new(false),
            settled: CancellationToken::new(),
        })
    }

    fn answered(&self, reply: Result<(), ReplyError>) -> Result<(), ReplyError> {
        if reply.is_ok() {
            self.answered.store(true, Ordering::Release);
            self.settled.cancel();
        }
        reply
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if self.answered.load(Ordering::Acquire) {
            return;
        }
        // Um pedido que o turno já interrompeu não está mais aberto; não há o que responder.
        let _ = match self.kind {
            Kind::Permission => self
                .replies
                .permission(&self.id, PermissionAnswer::Dismissed),
            Kind::Elicitation => self
                .replies
                .elicitation(&self.id, ElicitationAnswer::Cancel),
        };
    }
}
