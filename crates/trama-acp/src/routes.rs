//! Para onde vai o que o agente manda a cada sessão: o turno aberto nela, se há um.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol as acp;
use agent_client_protocol::v2::{self, schema};
use tokio::sync::{mpsc, watch};

use crate::requests::{self, ResponseChannel};
use crate::{ConfigSetting, Error, config};
use trama_core::external::{ConfigOption, Patch};

/// O que chega ao turno aberto de uma sessão, na ordem do fio.
#[derive(Debug)]
pub enum Inbound {
    /// Um `session/update` da sessão.
    Update(Box<schema::SessionUpdate>),
    /// Um `session/update` de um subagente da sessão, direto ou de um subagente dele.
    Child {
        session: schema::SessionId,
        update: Box<schema::SessionUpdate>,
    },
    /// Um pedido de permissão da sessão ou de um subagente dela.
    Permission(
        Box<crate::PermissionRequest>,
        v2::Responder<schema::RequestPermissionResponse>,
    ),
    /// Um pedido de elicitation da sessão ou de um subagente dela.
    Elicitation(
        Box<crate::ElicitationRequest>,
        v2::Responder<schema::CreateElicitationResponse>,
    ),
    /// O agente avisou que a elicitation em url terminou.
    ElicitationComplete(String),
    /// A resposta do `session/prompt` do turno: no ACP v2, a aceitação do prompt; no v1, o fim
    /// do turno, com a resposta inteira, que traz o uso.
    Accepted(Result<Option<Box<agent_client_protocol::v1::schema::PromptResponse>>, acp::Error>),
    /// A resposta do `session/close` de um turno cancelado que não parou.
    Closed(Result<schema::CloseSessionResponse, acp::Error>),
}

impl Inbound {
    /// Um pedido que não tem quem responda é interrompido; o resto some.
    pub(crate) fn interrupt(self) {
        match self {
            Self::Permission(_, responder) => ResponseChannel::Permission {
                options: Vec::new(),
                responder,
            }
            .interrupt(),
            Self::Elicitation(_, responder) => {
                ResponseChannel::Elicitation(responder).interrupt();
            }
            _ => {}
        }
    }
}

/// A rota aberta de uma sessão, para quem a abriu tirá-la sem tirar a de um turno mais novo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteId(u64);

/// As rotas das sessões do agente.
///
/// O handler da conexão entrega os updates na ordem do fio. Quando a conexão acaba, a tabela vira
/// `None`: as rotas caem, os turnos abertos veem o canal fechar e um turno novo já nasce sem rota.
#[derive(Debug, Clone)]
pub struct Routes(Arc<Mutex<Option<RoutingTable>>>);

#[derive(Debug, Default)]
struct RoutingTable {
    next: u64,
    configs: HashMap<schema::SessionId, ConfigState>,
    background: HashMap<schema::SessionId, BackgroundRoute>,
    titles: HashMap<schema::SessionId, (RouteId, watch::Sender<Patch<String>>)>,
    open: HashMap<schema::SessionId, (RouteId, mpsc::UnboundedSender<Inbound>)>,
    /// As sessões que trabalham ou esperam a pessoa, pelo último `state_update` de cada uma. Uma
    /// sessão nova começa ociosa.
    busy: HashSet<schema::SessionId>,
    /// A sessão mãe de cada subagente anunciado. O vínculo não acaba com o trabalho do subagente:
    /// a mãe pode mandar mensagem a ele de novo.
    parents: HashMap<schema::SessionId, schema::SessionId>,
    /// A sessão de cada elicitation em url, para o aviso de que ela terminou.
    urls: HashMap<schema::ElicitationId, schema::SessionId>,
}

#[derive(Debug)]
struct BackgroundRoute {
    id: RouteId,
    sender: mpsc::UnboundedSender<Inbound>,
    listening: bool,
}

#[derive(Debug, Default)]
struct ConfigState {
    revision: u64,
    options: Vec<ConfigOption>,
}

impl RoutingTable {
    /// A rota que recebe o que chega a `session`: a dela ou a da sessão mais próxima acima dela
    /// com turno aberto. O booleano diz se `session` é um subagente dessa sessão.
    fn route(
        &self,
        session: &schema::SessionId,
        request: bool,
    ) -> Option<(&mpsc::UnboundedSender<Inbound>, bool)> {
        let mut current = session;
        let mut background = None;
        for _ in 0..=self.parents.len() {
            if let Some((_, route)) = self.open.get(current) {
                return Some((route, current != session));
            }
            if background.is_none()
                && let Some(route) = self.background.get(current)
                && (!request || route.listening)
            {
                background = Some((&route.sender, current != session));
            }
            let Some(parent) = self.parents.get(current) else {
                break;
            };
            current = parent;
        }
        background
    }

    fn send(&self, session: &schema::SessionId, inbound: Inbound) {
        let request = matches!(inbound, Inbound::Permission(..) | Inbound::Elicitation(..));
        let unrouted = match self.route(session, request) {
            Some((route, _)) => route.send(inbound).err().map(|unsent| unsent.0),
            None => Some(inbound),
        };
        if let Some(inbound) = unrouted {
            inbound.interrupt();
        }
    }
}

/// Por que um turno não pôde abrir.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Refusal {
    /// A sessão tem um turno aberto, ou o agente trabalha nela por conta própria.
    #[error(
        "a sessão do agente ainda está trabalhando ou esperando uma ação da pessoa. Nada foi enviado; tente de novo quando esse trabalho acabar."
    )]
    Busy,
    /// A conexão com o agente já acabou.
    #[error(
        "o processo do agente desta sessão já acabou. Nada foi enviado; abra a sessão de novo para o agente subir outra vez."
    )]
    Ended,
}

impl Default for Routes {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Some(RoutingTable::default()))))
    }
}

impl Routes {
    pub(crate) fn register_background(
        &self,
        session: schema::SessionId,
        sender: mpsc::UnboundedSender<Inbound>,
        title: watch::Sender<Patch<String>>,
    ) -> Option<RouteId> {
        let mut guard = self.lock();
        let table = guard.as_mut()?;
        let id = RouteId(table.next);
        table.next += 1;
        table.titles.insert(session.clone(), (id, title));
        table.background.insert(
            session,
            BackgroundRoute {
                id,
                sender,
                listening: false,
            },
        );
        drop(guard);
        Some(id)
    }

    pub(crate) fn listen(&self, session: &schema::SessionId, id: RouteId, listening: bool) {
        if let Some(table) = self.lock().as_mut()
            && let Some(route) = table.background.get_mut(session)
            && route.id == id
        {
            route.listening = listening;
        }
    }

    pub(crate) fn remove_background(&self, session: &schema::SessionId, id: RouteId) {
        if let Some(table) = self.lock().as_mut()
            && table
                .background
                .get(session)
                .is_some_and(|route| route.id == id)
        {
            table.background.remove(session);
        }
    }

    pub(crate) fn remove_session(&self, session: &schema::SessionId, id: RouteId) {
        self.remove_background(session, id);
        if let Some(table) = self.lock().as_mut()
            && table
                .titles
                .get(session)
                .is_some_and(|(title, _)| *title == id)
        {
            table.titles.remove(session);
        }
    }

    pub(crate) fn initial_config(&self, session: &schema::SessionId, options: Vec<ConfigOption>) {
        if let Some(table) = self.lock().as_mut() {
            table.configs.entry(session.clone()).or_insert(ConfigState {
                revision: 0,
                options,
            });
        }
    }

    pub(crate) fn config_options(&self, session: &schema::SessionId) -> Vec<ConfigOption> {
        self.lock()
            .as_ref()
            .and_then(|table| table.configs.get(session))
            .map(|config| config.options.clone())
            .unwrap_or_default()
    }

    pub(crate) fn begin_config(
        &self,
        session: &schema::SessionId,
        id: &str,
        setting: &ConfigSetting,
    ) -> Result<u64, Error> {
        let mut guard = self.lock();
        let table = guard.as_mut().ok_or(Error::Disconnected {
            method: "session/set_config_option",
        })?;
        let config = table.configs.entry(session.clone()).or_default();
        config::validate(&config.options, id, setting)?;
        config.revision += 1;
        let revision = config.revision;
        drop(guard);
        Ok(revision)
    }

    pub(crate) fn complete_config(
        &self,
        session: &schema::SessionId,
        revision: u64,
        options: Vec<ConfigOption>,
    ) {
        if let Some(table) = self.lock().as_mut()
            && let Some(config) = table.configs.get_mut(session)
            && config.revision == revision
        {
            config.revision += 1;
            config.options = options;
        }
    }

    /// Manda o que chega à sessão para `route`, se ela está ociosa e a conexão segue de pé.
    pub(crate) fn open(
        &self,
        session: schema::SessionId,
        route: mpsc::UnboundedSender<Inbound>,
    ) -> Result<RouteId, Refusal> {
        let mut guard = self.lock();
        let Some(table) = guard.as_mut() else {
            return Err(Refusal::Ended);
        };
        if table.open.contains_key(&session) || table.busy.contains(&session) {
            return Err(Refusal::Busy);
        }
        let id = RouteId(table.next);
        table.next += 1;
        table.open.insert(session, (id, route));
        drop(guard);
        Ok(id)
    }

    /// Fecha o turno e encaminha o que chegou depois dele antes de liberar novas notificações.
    pub(crate) fn finish_turn(
        &self,
        session: &schema::SessionId,
        id: RouteId,
        inbound: &mut mpsc::UnboundedReceiver<Inbound>,
    ) {
        let mut guard = self.lock();
        if let Some(table) = guard.as_mut()
            && table.open.get(session).is_some_and(|(open, _)| *open == id)
        {
            table.open.remove(session);
            while let Ok(event) = inbound.try_recv() {
                table.send(session, event);
            }
        }
        inbound.close();
        while let Ok(event) = inbound.try_recv() {
            event.interrupt();
        }
        drop(guard);
    }

    /// Entrega uma notificação do agente ao turno da sessão dela. Update malformado é ignorado.
    pub(crate) fn handle_notification(&self, notification: acp::UntypedMessage) {
        let (method, params) = notification.into_parts();
        if method == crate::notifications::ELICITATION_COMPLETE {
            return self.complete(params);
        }
        if method != crate::notifications::SESSION_UPDATE {
            return;
        }
        let notification: schema::UpdateSessionNotification = match serde_json::from_value(params) {
            Ok(notification) => notification,
            Err(error) => {
                tracing::warn!("ignored a malformed ACP session update: {error}");
                return;
            }
        };
        let mut guard = self.lock();
        let Some(table) = guard.as_mut() else {
            return;
        };
        if let schema::SessionUpdate::SessionInfoUpdate(info) = &notification.update
            && let Some((_, title)) = table.titles.get(&notification.session_id)
        {
            use acp::schema::MaybeUndefined;
            match &info.title {
                MaybeUndefined::Undefined => {}
                MaybeUndefined::Null => {
                    title.send_replace(Patch::Cleared);
                }
                MaybeUndefined::Value(value) => {
                    title.send_replace(Patch::Set(value.clone()));
                }
            }
        }
        if let schema::SessionUpdate::ConfigOptionUpdate(update) = &notification.update {
            let config = table
                .configs
                .entry(notification.session_id.clone())
                .or_default();
            config.revision += 1;
            config.options = config::options(update.config_options.clone());
        }
        if let schema::SessionUpdate::StateUpdate(state) = &notification.update {
            if matches!(state, schema::StateUpdate::Idle(_)) {
                table.busy.remove(&notification.session_id);
            } else {
                table.busy.insert(notification.session_id.clone());
            }
        }
        if let schema::SessionUpdate::SubagentUpdate(subagent) = &notification.update {
            table
                .parents
                .entry(subagent.session_id.clone())
                .or_insert_with(|| notification.session_id.clone());
        }
        let Some((route, child)) = table.route(&notification.session_id, false) else {
            tracing::debug!(
                "dropped an update for ACP session {} with no open turn",
                notification.session_id
            );
            return;
        };
        let update = Box::new(notification.update);
        let _ = route.send(if child {
            Inbound::Child {
                session: notification.session_id,
                update,
            }
        } else {
            Inbound::Update(update)
        });
        drop(guard);
    }

    /// Entrega o pedido ao turno ou ao consumidor da sessão. Sem nenhum, ele é interrompido.
    pub(crate) fn permission(
        &self,
        request: schema::RequestPermissionRequest,
        responder: v2::Responder<schema::RequestPermissionResponse>,
    ) {
        let session = request.session_id.clone();
        let request = requests::permission(crate::RequestId::from(responder.id()), request);
        self.send(&session, Inbound::Permission(Box::new(request), responder));
    }

    /// Entrega uma elicitation ao turno da sessão que pergunta. A que não é de uma sessão, ou
    /// num modo que o Trama não mostra, não tem quem responda e é cancelada.
    pub(crate) fn elicitation(
        &self,
        request: schema::CreateElicitationRequest,
        responder: v2::Responder<schema::CreateElicitationResponse>,
    ) {
        let Some(request) = requests::elicitation(crate::RequestId::from(responder.id()), request)
        else {
            return ResponseChannel::Elicitation(responder).interrupt();
        };
        let session = schema::SessionId::new(request.session_id.as_str());
        let mut guard = self.lock();
        let Some(table) = guard.as_mut() else {
            return ResponseChannel::Elicitation(responder).interrupt();
        };
        if let crate::ElicitationMode::Url { elicitation_id, .. } = &request.mode {
            table.urls.insert(
                schema::ElicitationId::new(elicitation_id.as_str()),
                session.clone(),
            );
        }
        table.send(&session, Inbound::Elicitation(Box::new(request), responder));
        drop(guard);
    }

    /// Avisa o turno que a elicitation em url terminou.
    fn complete(&self, params: serde_json::Value) {
        let complete: schema::CompleteElicitationNotification = match serde_json::from_value(params)
        {
            Ok(complete) => complete,
            Err(error) => {
                tracing::warn!("ignored a malformed ACP elicitation completion: {error}");
                return;
            }
        };
        let mut guard = self.lock();
        let Some(table) = guard.as_mut() else {
            return;
        };
        let Some(session) = table.urls.remove(&complete.elicitation_id) else {
            tracing::debug!("ignored the completion of an unknown ACP elicitation");
            return;
        };
        if let Some((route, _)) = table.route(&session, false) {
            let _ = route.send(Inbound::ElicitationComplete(
                complete.elicitation_id.to_string(),
            ));
        }
        drop(guard);
    }

    /// Manda o pedido sob a mesma trava que protege as rotas.
    fn send(&self, session: &schema::SessionId, inbound: Inbound) {
        if let Some(table) = self.lock().as_ref() {
            table.send(session, inbound);
        } else {
            inbound.interrupt();
        }
    }

    /// A conexão acabou: todas as rotas caem.
    pub(crate) fn disconnect(&self) {
        self.lock().take();
    }

    fn lock(&self) -> MutexGuard<'_, Option<RoutingTable>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
#[path = "routes_tests.rs"]
mod tests;
