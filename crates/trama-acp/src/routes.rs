//! Para onde vai o que o agente manda a cada sessão: o turno aberto nela, se há um.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol as acp;
use agent_client_protocol::v2::schema;
use tokio::sync::mpsc;

/// O que chega ao turno aberto de uma sessão, na ordem do fio.
#[derive(Debug)]
pub(crate) enum Inbound {
    /// Um `session/update` da sessão.
    Update(Box<schema::SessionUpdate>),
    /// A resposta do `session/prompt` do turno.
    Accepted(Result<schema::PromptResponse, acp::Error>),
    /// A resposta do `session/close` de um turno cancelado que não parou.
    Closed(Result<schema::CloseSessionResponse, acp::Error>),
}

/// A rota aberta de uma sessão, para quem a abriu tirá-la sem tirar a de um turno mais novo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RouteId(u64);

/// As rotas das sessões do agente.
///
/// O handler da conexão entrega os updates na ordem do fio. Quando a conexão acaba, a tabela vira
/// `None`: as rotas caem, os turnos abertos veem o canal fechar e um turno novo já nasce sem rota.
#[derive(Debug, Clone)]
pub(crate) struct Routes(Arc<Mutex<Option<Table>>>);

#[derive(Debug, Default)]
struct Table {
    next: u64,
    open: HashMap<schema::SessionId, (RouteId, mpsc::UnboundedSender<Inbound>)>,
    /// As sessões que trabalham ou esperam a pessoa, pelo último `state_update` de cada uma. Uma
    /// sessão nova começa ociosa.
    busy: HashSet<schema::SessionId>,
}

/// Por que um turno não pôde abrir.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Refusal {
    /// A sessão tem um turno aberto, ou o agente trabalha nela por conta própria.
    Busy,
    /// A conexão com o agente já acabou.
    Ended,
}

impl Default for Routes {
    fn default() -> Self {
        Routes(Arc::new(Mutex::new(Some(Table::default()))))
    }
}

impl Routes {
    /// Manda o que chega à sessão para `route`, se ela está ociosa e a conexão segue de pé.
    pub(crate) fn open(
        &self,
        session: schema::SessionId,
        route: mpsc::UnboundedSender<Inbound>,
    ) -> Result<RouteId, Refusal> {
        let mut table = self.lock();
        let Some(table) = table.as_mut() else {
            return Err(Refusal::Ended);
        };
        if table.open.contains_key(&session) || table.busy.contains(&session) {
            return Err(Refusal::Busy);
        }
        let id = RouteId(table.next);
        table.next += 1;
        table.open.insert(session, (id, route));
        Ok(id)
    }

    /// Tira a rota da sessão, se ela ainda é `id`.
    pub(crate) fn close(&self, session: &schema::SessionId, id: RouteId) {
        if let Some(table) = self.lock().as_mut()
            && table.open.get(session).is_some_and(|(open, _)| *open == id)
        {
            table.open.remove(session);
        }
    }

    /// Entrega uma notificação do agente ao turno da sessão dela. Update malformado é ignorado.
    pub(crate) fn deliver(&self, notification: acp::UntypedMessage) {
        let (method, params) = notification.into_parts();
        if method != "session/update" {
            return;
        }
        let notification: schema::UpdateSessionNotification = match serde_json::from_value(params) {
            Ok(notification) => notification,
            Err(error) => {
                tracing::warn!("ignored a malformed ACP session update: {error}");
                return;
            }
        };
        let mut table = self.lock();
        let Some(table) = table.as_mut() else {
            return;
        };
        if let schema::SessionUpdate::StateUpdate(state) = &notification.update {
            if matches!(state, schema::StateUpdate::Idle(_)) {
                table.busy.remove(&notification.session_id);
            } else {
                table.busy.insert(notification.session_id.clone());
            }
        }
        if let Some((_, route)) = table.open.get(&notification.session_id) {
            let _ = route.send(Inbound::Update(Box::new(notification.update)));
        }
    }

    /// A conexão acabou: todas as rotas caem.
    pub(crate) fn disconnect(&self) {
        self.lock().take();
    }

    fn lock(&self) -> MutexGuard<'_, Option<Table>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
