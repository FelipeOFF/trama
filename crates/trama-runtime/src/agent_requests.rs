//! Os pedidos do agente externo no meio do turno: permissão (G12) e elicitation (G13).
//!
//! Cada pedido chega a quem lê o turno num [`crate::TurnEvent`], com o jeito de respondê-lo. Não
//! há política automática: um pedido que ninguém responde vai ao agente como `cancelled` quando o
//! último clone dele sai de cena, e o turno segue.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use trama_acp::{
    ElicitationAnswer, ElicitationRequest, PermissionAnswer, PermissionRequest, Replies,
    ReplyError, RequestId,
};
use trama_llm::CancellationToken;

use crate::ipc::{Answer, AnswerReceipt, Remote};

/// Um pedido de permissão do agente, à espera da escolha de quem lê o turno.
#[derive(Debug, Clone)]
pub struct PermissionPrompt {
    request: PermissionRequest,
    pending: Arc<Pending>,
}

impl PermissionPrompt {
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.pending).addr()
    }

    pub(crate) fn new(request: PermissionRequest, replies: Replies) -> Self {
        let pending = Pending::new(
            request.id.clone(),
            Responder::Agent(replies),
            Kind::Permission,
        );
        Self { request, pending }
    }

    /// The request of the app's turn, as a client of its socket rebuilds it (#139): the answer
    /// goes to the app.
    pub(crate) fn remote(request: PermissionRequest, remote: Remote) -> Self {
        let pending = Pending::new(request.id.clone(), Responder::App(remote), Kind::Permission);
        Self { request, pending }
    }

    /// O pedido, com as opções que o agente oferece.
    pub const fn request(&self) -> &PermissionRequest {
        &self.request
    }

    /// Se esta ocorrência do pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.pending.is_pending()
    }

    /// What fires when the request gets its answer, from any clone, or no clone is left.
    pub(crate) fn answered(&self) -> CancellationToken {
        self.pending.settled.clone()
    }

    /// A handle that does not keep the request open (#138).
    pub(crate) fn downgrade(&self) -> WeakPermission {
        WeakPermission {
            request: self.request.clone(),
            pending: Arc::downgrade(&self.pending),
        }
    }

    /// Responde ao agente. Uma opção que ele não ofereceu é recusada, e o pedido segue aberto.
    pub fn answer(&self, answer: PermissionAnswer) -> Result<(), ReplyError> {
        let reply = match &self.pending.responder {
            Responder::Agent(replies) => replies.permission(&self.request.id, answer),
            Responder::App(remote) => self.answer_remote(remote, answer),
        };
        self.pending.answered(reply)
    }

    fn answer_remote(&self, remote: &Remote, answer: PermissionAnswer) -> Result<(), ReplyError> {
        if let PermissionAnswer::Selected(option_id) = &answer
            && !self
                .request
                .options
                .iter()
                .any(|option| &option.option_id == option_id)
        {
            return Err(ReplyError::UnknownOption {
                id: self.request.id.clone(),
                option_id: option_id.clone(),
            });
        }
        self.pending.to_app(remote, Answer::Permission { answer })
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
    pub(crate) fn identity(&self) -> usize {
        Arc::as_ptr(&self.pending).addr()
    }

    pub(crate) fn new(request: ElicitationRequest, replies: Replies) -> Self {
        let pending = Pending::new(
            request.id.clone(),
            Responder::Agent(replies),
            Kind::Elicitation,
        );
        Self { request, pending }
    }

    /// The question of the app's turn, as a client of its socket rebuilds it (#139): the answer
    /// goes to the app.
    pub(crate) fn remote(request: ElicitationRequest, remote: Remote) -> Self {
        let pending = Pending::new(
            request.id.clone(),
            Responder::App(remote),
            Kind::Elicitation,
        );
        Self { request, pending }
    }

    /// A pergunta: um formulário ou uma página.
    pub const fn request(&self) -> &ElicitationRequest {
        &self.request
    }

    /// Se esta ocorrência do pedido ainda espera uma resposta.
    pub fn is_pending(&self) -> bool {
        self.pending.is_pending()
    }

    /// What fires when the question gets its answer, from any clone, or no clone is left.
    pub(crate) fn answered(&self) -> CancellationToken {
        self.pending.settled.clone()
    }

    /// A handle that does not keep the question open (#138).
    pub(crate) fn downgrade(&self) -> WeakElicitation {
        WeakElicitation {
            request: self.request.clone(),
            pending: Arc::downgrade(&self.pending),
        }
    }

    /// Responde ao agente.
    pub fn answer(&self, answer: ElicitationAnswer) -> Result<(), ReplyError> {
        let reply = match &self.pending.responder {
            Responder::Agent(replies) => replies.elicitation(&self.request.id, answer),
            Responder::App(remote) => self.pending.to_app(remote, Answer::Elicitation { answer }),
        };
        self.pending.answered(reply)
    }

    /// Before replying, get the CLI's receipt if it owns the request.
    pub fn answer_receipt(&self) -> Option<AnswerReceipt> {
        match &self.pending.responder {
            Responder::Agent(_) => None,
            Responder::App(remote) => remote.receipt(),
        }
    }
}

impl PartialEq for ElicitationPrompt {
    fn eq(&self, other: &Self) -> bool {
        self.request == other.request
    }
}

impl Eq for ElicitationPrompt {}

/// A permission request that the handle does not keep open: it answers while some prompt of the
/// request lives (#138).
#[derive(Debug, Clone)]
pub struct WeakPermission {
    request: PermissionRequest,
    pending: Weak<Pending>,
}

impl WeakPermission {
    pub(crate) fn upgrade(&self) -> Option<PermissionPrompt> {
        Some(PermissionPrompt {
            request: self.request.clone(),
            pending: self.pending.upgrade()?,
        })
    }
}

/// A question of the agent that the handle does not keep open (#138).
#[derive(Debug, Clone)]
pub struct WeakElicitation {
    request: ElicitationRequest,
    pending: Weak<Pending>,
}

impl WeakElicitation {
    pub(crate) fn upgrade(&self) -> Option<ElicitationPrompt> {
        Some(ElicitationPrompt {
            request: self.request.clone(),
            pending: self.pending.upgrade()?,
        })
    }
}

/// Who gets the answer of a request.
#[derive(Debug)]
enum Responder {
    /// The agent of a turn this process runs.
    Agent(Replies),
    /// The app that runs the turn, over its socket (#139). A request dropped without an answer
    /// stays open there.
    App(Remote),
}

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
    responder: Responder,
    kind: Kind,
    answered: AtomicBool,
    /// Fires on the answer, or when the last clone leaves without one (#138).
    settled: CancellationToken,
}

impl Pending {
    fn new(id: RequestId, responder: Responder, kind: Kind) -> Arc<Self> {
        Arc::new(Self {
            id,
            responder,
            kind,
            answered: AtomicBool::new(false),
            settled: CancellationToken::new(),
        })
    }

    fn is_pending(&self) -> bool {
        match &self.responder {
            Responder::Agent(replies) => replies.is_pending(&self.id),
            Responder::App(remote) => !self.answered.load(Ordering::Acquire) && remote.is_pending(),
        }
    }

    /// Sends the answer to the app, unless the request has one already or the connection fell.
    fn to_app(&self, remote: &Remote, answer: Answer) -> Result<(), ReplyError> {
        let id = self.id.clone();
        if !remote.is_pending() || self.answered.swap(true, Ordering::AcqRel) {
            return Err(ReplyError::NotPending { id });
        }
        if remote.send(answer) {
            Ok(())
        } else {
            Err(ReplyError::Disconnected { id })
        }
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
        if let Responder::Agent(replies) = &self.responder
            && !self.answered.load(Ordering::Acquire)
        {
            // A request the turn already interrupted is no longer open; nothing to answer.
            let _ = match self.kind {
                Kind::Permission => replies.permission(&self.id, PermissionAnswer::Dismissed),
                Kind::Elicitation => replies.elicitation(&self.id, ElicitationAnswer::Cancel),
            };
        }
        self.settled.cancel();
    }
}
