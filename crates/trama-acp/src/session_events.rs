//! O canal que entrega ao runtime o trabalho da sessão fora de um turno.
use crate::process::Process;
use crate::requests::{Pending, ResponseChannel};
use crate::routes::{Inbound, RouteId, Routes};
use crate::{ElicitationRequest, PermissionRequest, Replies, RequestId};
use crate::{Error, updates};
use agent_client_protocol::v2::schema;
use std::sync::{Arc, Mutex, PoisonError};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use trama_core::external::{ExternalEvent, Patch};

use crate::SessionId;
/// Um evento da sessão que não pertence a um turno aberto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    External(ExternalEvent),
    Child {
        session_id: SessionId,
        event: ExternalEvent,
    },
    Permission(PermissionRequest),
    Elicitation(ElicitationRequest),
    ElicitationComplete {
        elicitation_id: String,
    },
    Withdrawn(RequestId),
}

/// O canal da sessão, com respostas a pedidos fora de turno.
#[derive(Debug)]
pub struct SessionEvents {
    events: mpsc::UnboundedReceiver<SessionEvent>,
    replies: Replies,
}

impl SessionEvents {
    pub async fn next(&mut self) -> Option<SessionEvent> {
        self.events.recv().await
    }
    pub fn replies(&self) -> Replies {
        self.replies.clone()
    }
}

/// Guarda updates desde a resposta de abertura, mas só encaminha pedidos após a assinatura.
#[derive(Debug)]
pub struct Mailbox {
    session: schema::SessionId,
    id: Option<RouteId>,
    routes: Routes,
    receiver: Mutex<Option<mpsc::UnboundedReceiver<Inbound>>>,
    pub(crate) title: watch::Receiver<Patch<String>>,
}

impl Mailbox {
    pub(crate) fn new(process: &Process, session: schema::SessionId) -> Arc<Self> {
        let (sender, receiver) = mpsc::unbounded_channel();
        let (title_sender, title) = watch::channel(Patch::Unchanged);
        let id = process
            .routes
            .register_background(session.clone(), sender, title_sender);
        Arc::new(Self {
            session,
            id,
            routes: process.routes.clone(),
            receiver: Mutex::new(Some(receiver)),
            title,
        })
    }

    pub(crate) fn listen(self: &Arc<Self>, process: Arc<Process>) -> Result<SessionEvents, Error> {
        let mut inbound = self
            .receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
            .ok_or(Error::SessionEventsTaken)?;
        let (sender, events) = mpsc::unbounded_channel();
        let pending = Pending::default();
        let replies = Replies {
            pending: pending.clone(),
            scope: None,
        };
        let mailbox = self.clone();
        if let Some(id) = self.id {
            self.routes.listen(&self.session, id, true);
        }
        tokio::spawn(async move {
            let _process = process;
            let mut withdrawals: JoinSet<(RequestId, agent_client_protocol::RequestCancellation)> =
                JoinSet::new();
            loop {
                let inbound = tokio::select! {
                    biased;
                    () = sender.closed() => break,
                    Some(withdrawn) = withdrawals.join_next(), if !withdrawals.is_empty() => {
                        if let Ok((id, cancellation)) = withdrawn
                            && cancellation.is_cancelled() && pending.interrupt(&id) {
                            let _ = sender.send(SessionEvent::Withdrawn(id));
                        }
                        continue;
                    }
                    inbound = inbound.recv() => inbound,
                };
                let Some(inbound) = inbound else { break };
                let event = background_event(inbound, &pending, &mut withdrawals);
                if let Some(event) = event {
                    let _ = sender.send(event);
                }
            }
            if let Some(id) = mailbox.id {
                mailbox.routes.remove_background(&mailbox.session, id);
            }
            pending.interrupt_all(true);
            inbound.close();
            while let Ok(event) = inbound.try_recv() {
                event.interrupt();
            }
        });
        Ok(SessionEvents { events, replies })
    }
}

impl Drop for Mailbox {
    fn drop(&mut self) {
        if let Some(id) = self.id {
            self.routes.remove_session(&self.session, id);
        }
        let receiver = self
            .receiver
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(mut receiver) = receiver {
            receiver.close();
            while let Ok(event) = receiver.try_recv() {
                event.interrupt();
            }
        }
    }
}

fn background_event(
    inbound: Inbound,
    pending: &Pending,
    withdrawals: &mut JoinSet<(RequestId, agent_client_protocol::RequestCancellation)>,
) -> Option<SessionEvent> {
    match inbound {
        Inbound::Update(update) => updates::translate(*update).map(SessionEvent::External),
        Inbound::Child { session, update } => {
            updates::translate(*update).map(|event| SessionEvent::Child {
                session_id: session.to_string().into(),
                event,
            })
        }
        Inbound::ElicitationComplete(elicitation_id) => {
            Some(SessionEvent::ElicitationComplete { elicitation_id })
        }
        Inbound::Permission(request, responder) => {
            let request = *request;
            let options = request
                .options
                .iter()
                .map(|option| option.option_id.clone())
                .collect();
            pending
                .track(
                    request.id.clone(),
                    ResponseChannel::Permission { options, responder },
                    withdrawals,
                )
                .then_some(SessionEvent::Permission(request))
        }
        Inbound::Elicitation(request, responder) => {
            let request = *request;
            pending
                .track(
                    request.id.clone(),
                    ResponseChannel::Elicitation(responder),
                    withdrawals,
                )
                .then_some(SessionEvent::Elicitation(request))
        }
        other => {
            other.interrupt();
            None
        }
    }
}
