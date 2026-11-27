//! A sessão de uma thread no agente e os turnos dela.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol as acp;
use agent_client_protocol::v1::schema::PromptResponse as V1PromptResponse;
use agent_client_protocol::v2::schema;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{self, Instant};
use tokio_util::sync::CancellationToken;
use trama_core::external::{self, ConfigOption};
use trama_core::{ContentBlock, FailureCategory, StopReason, TurnId};

use crate::error::{agent_error, is_disconnection};
use crate::process::{Ending, Process, StartReason};
use crate::requests::{Pending, ResponseChannel};
use crate::routes::{Inbound, Refusal, RouteId};
use crate::usage::TurnUsage;
use crate::{
    ConfigSetting, Error, Failure, Outcome, Prompt, Replies, RequestId, SessionBinding, TurnEnd,
    TurnEvent, TurnStream, config, prompt, updates,
};

/// Quantos eventos esperam na fila quando quem consome lê mais devagar que o agente manda.
const BUFFER: usize = 64;

/// A sessão do agente para uma thread.
#[derive(Debug, Clone)]
pub struct Session {
    id: schema::SessionId,
    /// O checkout em que a sessão trabalha.
    cwd: PathBuf,
    process: Arc<Process>,
    state: Arc<Mutex<State>>,
    mailbox: Arc<crate::session_events::Mailbox>,
    pub(crate) config_rejections: Arc<Vec<Error>>,
    pub(crate) mcp_left_out: Arc<Vec<crate::McpLeftOut>>,
    pub(crate) mcp_servers: Arc<Vec<String>>,
    pub(crate) additional_directories: Arc<[PathBuf]>,
}

/// O que muda na sessão enquanto ela vive, compartilhado entre os clones dela.
#[derive(Debug)]
struct State {
    /// O último turno da thread que a sessão viu.
    cursor: Option<TurnId>,
}

impl Session {
    pub(crate) fn new(
        id: schema::SessionId,
        cwd: PathBuf,
        process: Arc<Process>,
        cursor: Option<TurnId>,
        config: Vec<ConfigOption>,
    ) -> Self {
        process.routes.initial_config(&id, config);
        let mailbox = crate::session_events::Mailbox::new(&process, id.clone());
        Self {
            id,
            cwd,
            process,
            state: Arc::new(Mutex::new(State { cursor })),
            mailbox,
            config_rejections: Arc::new(Vec::new()),
            mcp_left_out: Arc::new(Vec::new()),
            mcp_servers: Arc::new(Vec::new()),
            additional_directories: Arc::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// Recebe os eventos que chegam fora de um turno.
    pub fn events(&self) -> Result<crate::SessionEvents, Error> {
        self.mailbox.listen(self.process.clone())
    }

    /// O título mais recente na ordem do fio, inclusive antes, durante e depois dos turnos.
    /// `Unchanged` indica que o agente ainda não mandou título; `Cleared`, que o removeu.
    /// O último valor continua disponível depois de o processo encerrar.
    pub fn titles(&self) -> tokio::sync::watch::Receiver<external::Patch<String>> {
        self.mailbox.title.clone()
    }

    /// Se o processo da sessão já acabou: ela não recebe mais nada, e o próximo uso do agente
    /// sobe outro processo, onde ela pode ser retomada pelo [`Session::binding`].
    pub fn has_ended(&self) -> bool {
        self.process.has_ended()
    }

    /// O id que o agente deu à sessão.
    pub fn id(&self) -> crate::SessionId {
        self.id.to_string().into()
    }

    /// As config options da sessão, como modo e modelo, com o valor atual de cada uma (G10).
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.process.routes.config_options(&self.id)
    }

    /// As escolhas recusadas ao abrir a sessão, com o motivo de cada recusa.
    pub fn config_rejections(&self) -> &[Error] {
        &self.config_rejections
    }

    /// Os servidores MCP da [`SessionSetup`](crate::SessionSetup) que ficaram fora da sessão,
    /// cada um com o motivo.
    pub fn mcp_left_out(&self) -> &[crate::McpLeftOut] {
        &self.mcp_left_out
    }

    /// Os nomes dos servidores MCP que a sessão levou ao agente no `session/new` ou no
    /// `session/resume` que a abriu, na ordem.
    pub fn mcp_servers(&self) -> &[String] {
        &self.mcp_servers
    }

    /// Whether the directories still match those sent when opening or resuming this session.
    pub fn works_in(&self, directories: &[PathBuf]) -> bool {
        self.additional_directories.len() == directories.len()
            && self
                .additional_directories
                .iter()
                .zip(directories)
                .all(|(previous, next)| *previous == crate::meta::canonical(next))
    }

    /// Muda uma config option da sessão com `session/set_config_option` (G10).
    ///
    /// Um valor fora da lista da opção é recusado antes de ir para o agente. Quando o agente
    /// aceita, a sessão fica com as opções que ele devolve; quando ele recusa, com as que tinha.
    pub async fn set_config(&self, config_id: &str, setting: ConfigSetting) -> Result<(), Error> {
        let revision = self
            .process
            .routes
            .begin_config(&self.id, config_id, &setting)?;
        let method = "session/set_config_option";
        let options = if self.process.v1().is_some() {
            let request = crate::v1::set_config(&self.id, config_id, &setting);
            let response = self.process.request(method, request).await?;
            crate::v1::config_options(response.config_options)
        } else {
            let request = schema::SetSessionConfigOptionRequest::new(
                self.id.clone(),
                config_id,
                setting.wire(),
            );
            let response = self.process.request(method, request).await?;
            config::options(response.config_options)
        };
        self.process
            .routes
            .complete_config(&self.id, revision, options);
        Ok(())
    }

    /// O que o runtime guarda para continuar a sessão: o id, o checkout e o último turno da
    /// thread que o agente já recebeu.
    pub fn binding(&self) -> SessionBinding {
        SessionBinding {
            session_id: self.id(),
            cwd: self.cwd.clone(),
            cursor: self.state().cursor,
        }
    }

    /// Para um terminal do agente nesta sessão (G04). O fim dele chega como update do terminal.
    pub async fn cancel_terminal(&self, terminal_id: &crate::TerminalId) -> Result<(), Error> {
        self.process.require_v2("terminal/cancel")?;
        let request = schema::CancelTerminalRequest::new(self.id.clone(), terminal_id.as_str());
        self.process.request("terminal/cancel", request).await?;
        Ok(())
    }

    /// Para uma tool call do agente nesta sessão. O fim dela chega como update do card.
    pub async fn cancel_tool_call(&self, tool_call_id: &crate::ToolCallId) -> Result<(), Error> {
        self.process.require_v2("tool_call/cancel")?;
        let request = schema::CancelToolCallRequest::new(self.id.clone(), tool_call_id.as_str());
        self.process.request("tool_call/cancel", request).await?;
        Ok(())
    }

    /// Para o trabalho de um subagente desta sessão, pela sessão dele (G10). A sessão do
    /// subagente continua, e a mãe pode mandar mensagem a ela de novo.
    pub fn cancel_subagent(&self, session_id: &crate::SessionId) -> Result<(), Error> {
        let cancel =
            schema::CancelSessionNotification::new(schema::SessionId::new(session_id.as_str()));
        self.process
            .notify(cancel)
            .map_err(|error| Error::from_acp("session/cancel", error))
    }

    /// Manda o prompt e devolve o turno aos pedaços, até o `idle` do agente.
    ///
    /// Num turno da thread ([`Prompt::in_turn`]), o transcript que a sessão ainda não viu vai
    /// antes do texto, e a sessão passa a ter visto o turno quando o agente aceita o prompt.
    ///
    /// Uma sessão ocupada ou de um processo encerrado recusa o prompt com
    /// [`PromptRefusal`](crate::PromptRefusal), sem enviar nada nem abrir turno.
    /// Falhas depois do envio chegam no fim do stream, preservando o parcial.
    ///
    /// Quando `cancel` dispara, o agente recebe `session/cancel`, e o prompt ainda sem resposta
    /// recebe `$/cancel_request`. O turno espera o `idle` dele; se a sessão não para no prazo,
    /// o Trama a fecha com `session/close`, e se ela não fecha no prazo, reinicia o agente
    /// (G08). Em todos os casos o turno termina cancelado, com o parcial, e nada é reenviado.
    ///
    /// Precisa ser chamado dentro de um runtime tokio.
    pub fn prompt<'a>(
        &self,
        prompt: impl Into<Prompt<'a>>,
        cancel: CancellationToken,
    ) -> Result<TurnStream, Refusal> {
        let prompt = prompt.into();
        if self.process.has_ended() {
            return Err(Refusal::Ended);
        }
        let (route, inbound) = mpsc::unbounded_channel();
        let route_id = self.process.routes.open(self.id.clone(), route.clone())?;
        let (sender, events) = mpsc::channel(BUFFER);

        let mut texts = Vec::new();
        if let Some((_, transcript)) = prompt.turn
            && let Some(history) = prompt::handoff(transcript, self.state().cursor)
        {
            texts.push(history);
        }
        texts.push(prompt.text);
        // A resposta entra na fila do turno na ordem do fio, junto dos updates: o que vem antes
        // dela é do estado anterior da sessão.
        let accepted = route.clone();
        let seen = prompt.turn.map(|(turn, _)| turn);
        let state = self.state.clone();
        let accept = move |response: Result<Option<Box<V1PromptResponse>>, acp::Error>| {
            if response.is_ok()
                && let Some(turn) = seen
            {
                lock(&state).cursor = Some(turn);
            }
            let _ = accepted.send(Inbound::Accepted(response));
        };
        let published = if let Some(translator) = self.process.translator() {
            // No v1, a resposta é o fim do turno, e o pedido fica aberto até lá: cancelar é só o
            // `session/cancel`.
            translator.begin_prompt(&self.id);
            let request = crate::v1::prompt(&self.id, texts, &prompt.links);
            self.process
                .send_ordered(request, move |response| {
                    accept(response.map(|response| Some(Box::new(response))));
                })
                .map(|_| None)
        } else {
            let links = prompt.links.iter().map(|link| {
                schema::ContentBlock::ResourceLink(schema::ResourceLink::new(&link.name, &link.uri))
            });
            let blocks = texts
                .into_iter()
                .map(schema::ContentBlock::from)
                .chain(links)
                .collect();
            let request = schema::PromptRequest::new(self.id.clone(), blocks);
            self.process
                .send_ordered(request, move |response| accept(response.map(|_| None)))
                .map(Some)
        };
        let prompt_request = match published {
            Ok(handle) => handle,
            Err(error) => {
                let _ = route.send(Inbound::Accepted(Err(error)));
                None
            }
        };

        let pending = Pending::default();
        let turn = Turn {
            session: self.id.clone(),
            process: self.process.clone(),
            route_id,
            // Fraca: quando a conexão cai, a rota some, e o turno vê o canal fechar.
            route: route.downgrade(),
            inbound,
            cancel,
            prompt_request,
            pending: pending.clone(),
            withdrawals: JoinSet::new(),
            usage: TurnUsage::default(),
        };
        tokio::spawn(turn.run(sender));
        Ok(TurnStream {
            events,
            replies: Replies {
                pending,
                scope: None,
            },
        })
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Um turno aberto, lido numa task própria.
struct Turn {
    session: schema::SessionId,
    process: Arc<Process>,
    route_id: RouteId,
    route: mpsc::WeakUnboundedSender<Inbound>,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    cancel: CancellationToken,
    /// O `session/prompt`, para o `$/cancel_request` enquanto ele não tem resposta. No ACP v1,
    /// não há.
    prompt_request: Option<acp::RequestCancellationHandle>,
    /// Os pedidos do agente que esperam a resposta de quem chama.
    pending: Pending,
    /// A espera pela desistência do agente, uma por pedido aberto.
    withdrawals: JoinSet<(RequestId, acp::RequestCancellation)>,
    /// O uso que o agente informou no turno até aqui (J25).
    usage: TurnUsage,
}

/// Até onde foi o cancelamento do turno (G08).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stopping {
    /// Ninguém cancelou.
    No,
    /// O agente recebeu `session/cancel` e tem até o instante para parar.
    Cancelling(Instant),
    /// A sessão não parou; o agente recebeu `session/close` e tem até o instante para fechá-la.
    Closing(Instant),
}

impl Turn {
    async fn run(mut self, sender: mpsc::Sender<crate::turn::Delivery>) {
        let mut content = Vec::new();
        let outcome = tokio::select! {
            biased;
            // Quem consumia descartou o stream: não há a quem entregar o fim.
            () = sender.closed() => None,
            outcome = self.read(&mut content, &sender) => Some(outcome),
        };
        // Nada responde mais aos pedidos deste turno, nem aos que ainda estão na fila.
        self.pending.interrupt_all(true);
        self.process
            .routes
            .finish_turn(&self.session, self.route_id, &mut self.inbound);
        if let Some(outcome) = outcome {
            if let Some(usage) = std::mem::take(&mut self.usage).take() {
                let _ = sender.send((TurnEvent::Usage(usage), None)).await;
            }
            let _ = sender
                .send((TurnEvent::End(TurnEnd { outcome, content }), None))
                .await;
        }
    }

    /// Lê o que chega à sessão até o fim do turno, aplicando cada evento externo a `content`.
    async fn read(
        &mut self,
        content: &mut Vec<ContentBlock>,
        sender: &mpsc::Sender<crate::turn::Delivery>,
    ) -> Outcome {
        let mut accepted = false;
        let mut stopping = Stopping::No;
        loop {
            let deadline = match stopping {
                Stopping::No => None,
                Stopping::Cancelling(deadline) | Stopping::Closing(deadline) => Some(deadline),
            };
            let inbound = tokio::select! {
                biased;
                () = self.cancel.cancelled(), if stopping == Stopping::No => {
                    self.send_cancel();
                    self.pending.interrupt_all(false);
                    stopping = Stopping::Cancelling(Instant::now() + self.process.deadlines.cancel);
                    continue;
                }
                () = time::sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                    // O ACP v1 não fecha a sessão: o agente reinicia direto.
                    if matches!(stopping, Stopping::Closing(_)) || self.process.v1().is_some() {
                        tracing::warn!(session = %self.session, "the ACP session did not close in time");
                        return self.restart_agent();
                    }
                    self.send_close();
                    stopping = Stopping::Closing(Instant::now() + self.process.deadlines.close);
                    continue;
                }
                Some(withdrawn) = self.withdrawals.join_next(), if !self.withdrawals.is_empty() => {
                    if let Ok((id, cancellation)) = withdrawn
                        && cancellation.is_cancelled()
                        && self.pending.interrupt(&id)
                    {
                        send_turn_event(sender, TurnEvent::Withdrawn(id)).await;
                    }
                    continue;
                }
                inbound = self.inbound.recv() => inbound,
            };
            if let Some(outcome) = self
                .receive(
                    inbound,
                    &mut accepted,
                    stopping != Stopping::No,
                    content,
                    sender,
                )
                .await
            {
                return outcome;
            }
        }
    }

    async fn receive(
        &mut self,
        inbound: Option<Inbound>,
        accepted: &mut bool,
        cancelling: bool,
        content: &mut Vec<ContentBlock>,
        sender: &mpsc::Sender<crate::turn::Delivery>,
    ) -> Option<Outcome> {
        match inbound {
            None if cancelling => Some(Outcome::Cancelled),
            None => Some(Outcome::Failed(self.process.ending().await.failure())),
            Some(Inbound::Accepted(result)) => self.acceptance(result, accepted, cancelling).await,
            Some(Inbound::Closed(Err(error)))
                if error.code != acp::ErrorCode::RESOURCE_NOT_FOUND
                    && !is_disconnection(&error) =>
            {
                tracing::warn!(session = %self.session, "the ACP session did not close: {error}");
                Some(self.restart_agent())
            }
            Some(Inbound::Closed(_)) => Some(Outcome::Cancelled),
            Some(Inbound::Update(update)) => {
                self.receive_update(*update, *accepted, content, sender)
                    .await
            }
            Some(inbound) => {
                self.receive_request(inbound, cancelling, sender).await;
                None
            }
        }
    }

    async fn acceptance(
        &mut self,
        result: Result<Option<Box<V1PromptResponse>>, acp::Error>,
        accepted: &mut bool,
        cancelling: bool,
    ) -> Option<Outcome> {
        match result {
            Ok(None) => {
                *accepted = true;
                None
            }
            Ok(Some(response)) => {
                self.usage.v1_response(&response);
                Some(crate::v1::outcome(response.stop_reason))
            }
            Err(_) if cancelling => Some(Outcome::Cancelled),
            Err(error) if is_disconnection(&error) => {
                Some(Outcome::Failed(self.process.ending().await.failure()))
            }
            Err(error) => Some(Outcome::Failed(agent_error(
                error.code.value(),
                &error.message,
            ))),
        }
    }

    async fn receive_update(
        &mut self,
        update: schema::SessionUpdate,
        accepted: bool,
        content: &mut Vec<ContentBlock>,
        sender: &mpsc::Sender<crate::turn::Delivery>,
    ) -> Option<Outcome> {
        match update {
            schema::SessionUpdate::StateUpdate(schema::StateUpdate::Idle(idle)) if accepted => {
                self.usage.idle(&idle);
                // O trabalho que segue depois do turno entra antes do fim.
                if let Some(work) = idle.background {
                    let event = updates::background(work);
                    external::apply(content, event.clone());
                    send_turn_event(sender, TurnEvent::External(event)).await;
                }
                Some(outcome(idle.stop_reason))
            }
            // Antes da resposta ao prompt, idle ainda descreve o estado anterior.
            update => {
                if let Some(event) = updates::translate(update) {
                    self.usage.observe(&event);
                    external::apply(content, event.clone());
                    send_turn_event(sender, TurnEvent::External(event)).await;
                }
                None
            }
        }
    }

    async fn receive_request(
        &mut self,
        inbound: Inbound,
        cancelling: bool,
        sender: &mpsc::Sender<crate::turn::Delivery>,
    ) {
        match inbound {
            Inbound::Permission(request, responder) => {
                let request = *request;
                let id = request.id.clone();
                let options = request
                    .options
                    .iter()
                    .map(|option| option.option_id.clone())
                    .collect();
                let open = ResponseChannel::Permission { options, responder };
                if self.open(id.clone(), open, cancelling) {
                    send_delivery(
                        sender,
                        (
                            TurnEvent::Permission(request),
                            Some(self.pending.replies_for(&id)),
                        ),
                    )
                    .await;
                }
            }
            Inbound::Elicitation(request, responder) => {
                let request = *request;
                let id = request.id.clone();
                if self.open(
                    id.clone(),
                    ResponseChannel::Elicitation(responder),
                    cancelling,
                ) {
                    send_delivery(
                        sender,
                        (
                            TurnEvent::Elicitation(request),
                            Some(self.pending.replies_for(&id)),
                        ),
                    )
                    .await;
                }
            }
            Inbound::ElicitationComplete(elicitation_id) => {
                send_turn_event(sender, TurnEvent::ElicitationComplete { elicitation_id }).await;
            }
            Inbound::Child { session, update } => {
                if let Some(event) = updates::translate(*update) {
                    let session_id = session.to_string().into();
                    send_turn_event(sender, TurnEvent::Child { session_id, event }).await;
                }
            }
            Inbound::Accepted(_) | Inbound::Closed(_) | Inbound::Update(_) => {
                unreachable!("turn state is handled before requests")
            }
        }
    }

    /// Abre o pedido para quem chama responder. Durante o cancelamento, não há o que responder,
    /// e o pedido é interrompido na hora.
    fn open(&mut self, id: RequestId, open: ResponseChannel, cancelling: bool) -> bool {
        if cancelling {
            open.interrupt();
            return false;
        }
        self.pending.track(id, open, &mut self.withdrawals)
    }

    /// A sessão cancelada não fechou: o Trama reinicia o agente, o que encerra as outras sessões
    /// com o motivo, e este turno termina cancelado com o parcial (G08).
    fn restart_agent(&self) -> Outcome {
        self.process
            .terminate(Ending::Restarted(StartReason::CloseFailed));
        Outcome::Cancelled
    }

    /// Pede ao agente que pare o turno, e cancela o prompt se ele ainda não tem resposta.
    fn send_cancel(&self) {
        let cancel = schema::CancelSessionNotification::new(self.session.clone());
        if let Err(error) = self.process.notify(cancel) {
            tracing::debug!("could not send session/cancel: {error}");
        }
        if let Some(prompt) = &self.prompt_request
            && let Err(error) = prompt.cancel()
        {
            tracing::debug!("could not send $/cancel_request: {error}");
        }
    }

    /// Fecha a sessão que não parou depois do `session/cancel`.
    fn send_close(&self) {
        let Some(route) = self.route.upgrade() else {
            return;
        };
        let close = schema::CloseSessionRequest::new(self.session.clone());
        let published = self.process.send_ordered(close, move |response| {
            let _ = route.send(Inbound::Closed(response));
        });
        if let Err(error) = published {
            tracing::debug!("could not send session/close: {error}");
        }
    }
}

/// O fim do turno pelo motivo de parada do `idle` (G15): `end_turn`, `max_tokens` e `refusal`
/// passam direto, `max_turn_requests` vira `max_tokens`. Um `idle` sem motivo encerra o turno
/// como fim natural.
pub fn outcome(stop: Option<schema::StopReason>) -> Outcome {
    use schema::StopReason as Wire;
    let stop = match stop {
        None | Some(Wire::EndTurn) => StopReason::EndTurn,
        Some(Wire::MaxTokens | Wire::MaxTurnRequests) => StopReason::MaxTokens,
        Some(Wire::Refusal) => StopReason::Refusal,
        Some(Wire::Cancelled) => return Outcome::Cancelled,
        Some(Wire::Error(stopped)) => {
            return Outcome::Failed(match stopped.error {
                Some(error) => agent_error(error.code.into(), &error.message),
                None => Failure::new(
                    FailureCategory::Unknown,
                    "o turno do agente falhou sem detalhes do erro",
                ),
            });
        }
        Some(_) => {
            return Outcome::Failed(Failure::new(
                FailureCategory::Unknown,
                "o agente terminou o turno por um motivo que o Trama não reconhece",
            ));
        }
    };
    Outcome::Completed { stop }
}

/// Entrega um evento a quem consome.
async fn send_turn_event(sender: &mpsc::Sender<crate::turn::Delivery>, event: TurnEvent) {
    send_delivery(sender, (event, None)).await;
}

async fn send_delivery(
    sender: &mpsc::Sender<crate::turn::Delivery>,
    delivery: crate::turn::Delivery,
) {
    if sender.send(delivery).await.is_err() {
        // O `closed` do `select!` de `run` encerra a task.
        std::future::pending::<()>().await;
    }
}
