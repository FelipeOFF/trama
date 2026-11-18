//! A sessão de uma thread no agente e os turnos dela.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use agent_client_protocol as acp;
use agent_client_protocol::v2::schema;
use tokio::sync::mpsc;
use tokio::task::JoinSet;
use tokio::time::{self, Instant};
use tokio_util::sync::CancellationToken;
use trama_core::external::{self, ConfigOption, ExternalEvent};
use trama_core::{ContentBlock, FailureCategory, StopReason, TurnId};

use crate::process::{Ending, Process, StartReason};
use crate::requests::{self, Open, Pending};
use crate::routes::{Inbound, Refusal, RouteId};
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
}

/// O que muda na sessão enquanto ela vive, compartilhado entre os clones dela.
#[derive(Debug)]
struct State {
    /// O último turno da thread que a sessão viu.
    cursor: Option<TurnId>,
    /// As config options da sessão, com o valor atual de cada uma.
    config: Vec<ConfigOption>,
}

impl Session {
    pub(crate) fn new(
        id: schema::SessionId,
        cwd: PathBuf,
        process: Arc<Process>,
        cursor: Option<TurnId>,
        config: Vec<ConfigOption>,
    ) -> Self {
        Session {
            id,
            cwd,
            process,
            state: Arc::new(Mutex::new(State { cursor, config })),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    /// O id que o agente deu à sessão.
    pub fn id(&self) -> &str {
        &self.id.0
    }

    /// As config options da sessão, como modo e modelo, com o valor atual de cada uma (G10).
    pub fn config_options(&self) -> Vec<ConfigOption> {
        self.state().config.clone()
    }

    /// Muda uma config option da sessão com `session/set_config_option` (G10).
    ///
    /// Um valor fora da lista da opção é recusado antes de ir para o agente. Quando o agente
    /// aceita, a sessão fica com as opções que ele devolve; quando ele recusa, com as que tinha.
    pub async fn set_config(&self, config_id: &str, setting: ConfigSetting) -> Result<(), Error> {
        let fits = {
            let state = self.state();
            let Some(option) = state
                .config
                .iter()
                .find(|option| option.config_id == config_id)
            else {
                return Err(Error::UnknownConfigOption {
                    config_id: config_id.to_owned(),
                });
            };
            setting.fits(option)
        };
        if !fits {
            return Err(Error::UnlistedConfigValue {
                config_id: config_id.to_owned(),
                value: setting.to_string(),
            });
        }
        let request =
            schema::SetSessionConfigOptionRequest::new(self.id.clone(), config_id, setting.wire());
        let response = self
            .process
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|error| Error::from_acp("session/set_config_option", error))?;
        self.state().config = config::options(response.config_options);
        Ok(())
    }

    /// O que o runtime guarda para continuar a sessão: o id, o checkout e o último turno da
    /// thread que o agente já recebeu.
    pub fn binding(&self) -> SessionBinding {
        SessionBinding {
            session_id: self.id.to_string(),
            cwd: self.cwd.clone(),
            cursor: self.state().cursor,
        }
    }

    /// Para um terminal do agente nesta sessão (G04). O fim dele chega como update do terminal.
    pub async fn cancel_terminal(&self, terminal_id: &str) -> Result<(), Error> {
        let request = schema::CancelTerminalRequest::new(self.id.clone(), terminal_id.to_owned());
        self.process
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|error| Error::from_acp("terminal/cancel", error))?;
        Ok(())
    }

    /// Para uma tool call do agente nesta sessão. O fim dela chega como update do card.
    pub async fn cancel_tool_call(&self, tool_call_id: &str) -> Result<(), Error> {
        let request = schema::CancelToolCallRequest::new(self.id.clone(), tool_call_id.to_owned());
        self.process
            .connection
            .send_request(request)
            .block_task()
            .await
            .map_err(|error| Error::from_acp("tool_call/cancel", error))?;
        Ok(())
    }

    /// Para o trabalho de um subagente desta sessão, pela sessão dele (G10). A sessão do
    /// subagente continua, e a mãe pode mandar mensagem a ela de novo.
    pub fn cancel_subagent(&self, session_id: &str) -> Result<(), Error> {
        let cancel = schema::CancelSessionNotification::new(schema::SessionId::new(session_id));
        self.process
            .connection
            .send_notification(cancel)
            .map_err(|error| Error::from_acp("session/cancel", error))
    }

    /// Manda o prompt e devolve o turno aos pedaços, até o `idle` do agente.
    ///
    /// Num turno da thread ([`Prompt::in_turn`]), o transcript que a sessão ainda não viu vai
    /// antes do texto, e a sessão passa a ter visto o turno quando o agente aceita o prompt.
    ///
    /// Nada falha aqui: um prompt recusado ou a conexão que cai chegam no fim do stream, como
    /// falha. Com a sessão ainda trabalhando ou esperando a pessoa, nada é enviado, e o turno
    /// termina com o motivo. O mesmo vale para uma sessão de um processo do agente que já acabou:
    /// ela não continua no processo novo.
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
    ) -> TurnStream {
        let prompt = prompt.into();
        if self.process.has_ended() {
            return TurnStream::refused(refused_prompt(Refusal::Ended));
        }
        let (route, inbound) = mpsc::unbounded_channel();
        let route_id = match self.process.routes.open(self.id.clone(), route.clone()) {
            Ok(route_id) => route_id,
            Err(refusal) => return TurnStream::refused(refused_prompt(refusal)),
        };
        let (sender, events) = mpsc::channel(BUFFER);

        let mut blocks = Vec::new();
        if let Some((_, transcript)) = prompt.turn
            && let Some(history) = prompt::handoff(transcript, self.state().cursor)
        {
            blocks.push(schema::ContentBlock::from(history));
        }
        blocks.push(schema::ContentBlock::from(prompt.text));
        let request = schema::PromptRequest::new(self.id.clone(), blocks);
        let request = self.process.connection.prepare_request(request);
        let prompt_request = request.cancellation_handle();
        // A resposta entra na fila do turno na ordem do fio, junto dos updates: o que vem antes
        // dela é do estado anterior da sessão.
        let accepted = route.clone();
        let seen = prompt.turn.map(|(turn, _)| turn);
        let state = self.state.clone();
        let published = request.on_receiving_result(move |response| {
            if response.is_ok()
                && let Some(turn) = seen
            {
                lock(&state).cursor = Some(turn);
            }
            let _ = accepted.send(Inbound::Accepted(response));
            std::future::ready(Ok(()))
        });
        if let Err(error) = published {
            let _ = route.send(Inbound::Accepted(Err(error)));
        }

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
            state: self.state.clone(),
        };
        tokio::spawn(turn.run(sender));
        TurnStream {
            events,
            replies: Replies { pending },
        }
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
    /// O `session/prompt`, para o `$/cancel_request` enquanto ele não tem resposta.
    prompt_request: acp::RequestCancellationHandle,
    /// Os pedidos do agente que esperam a resposta de quem chama.
    pending: Pending,
    /// A espera pela desistência do agente, uma por pedido aberto.
    withdrawals: JoinSet<(RequestId, acp::RequestCancellation)>,
    state: Arc<Mutex<State>>,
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
    async fn run(mut self, sender: mpsc::Sender<TurnEvent>) {
        let mut content = Vec::new();
        let outcome = tokio::select! {
            biased;
            // Quem consumia descartou o stream: não há a quem entregar o fim.
            () = sender.closed() => None,
            outcome = self.read(&mut content, &sender) => Some(outcome),
        };
        // Nada responde mais aos pedidos deste turno, nem aos que ainda estão na fila.
        self.pending.interrupt_all(true);
        self.process.routes.close(&self.session, self.route_id);
        self.inbound.close();
        while let Ok(inbound) = self.inbound.try_recv() {
            inbound.interrupt();
        }
        if let Some(outcome) = outcome {
            let _ = sender
                .send(TurnEvent::End(TurnEnd { outcome, content }))
                .await;
        }
    }

    /// Lê o que chega à sessão até o fim do turno, aplicando cada evento externo a `content`.
    async fn read(
        &mut self,
        content: &mut Vec<ContentBlock>,
        sender: &mpsc::Sender<TurnEvent>,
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
                    if let Stopping::Closing(_) = stopping {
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
                        deliver(sender, TurnEvent::Withdrawn(id)).await;
                    }
                    continue;
                }
                inbound = self.inbound.recv() => inbound,
            };
            let cancelling = stopping != Stopping::No;
            match inbound {
                None if cancelling => return Outcome::Cancelled,
                None => return Outcome::Failed(self.process.ending().await.failure()),
                Some(Inbound::Accepted(Ok(_))) => accepted = true,
                // A mensagem não entrou na sessão: nada foi enviado.
                Some(Inbound::Accepted(Err(_))) if cancelling => return Outcome::Cancelled,
                Some(Inbound::Accepted(Err(error))) if is_disconnection(&error) => {
                    return Outcome::Failed(self.process.ending().await.failure());
                }
                Some(Inbound::Accepted(Err(error))) => {
                    return Outcome::Failed(agent_error(error.code.value(), &error.message));
                }
                Some(Inbound::Closed(Err(error)))
                    // Fechar uma sessão que o agente não tem mais conta como fechada.
                    if error.code != acp::ErrorCode::RESOURCE_NOT_FOUND
                        && !is_disconnection(&error) =>
                {
                    tracing::warn!(session = %self.session, "the ACP session did not close: {error}");
                    return self.restart_agent();
                }
                Some(Inbound::Closed(_)) => return Outcome::Cancelled,
                Some(Inbound::Permission(request, responder)) => {
                    let id = RequestId::from(responder.id());
                    let request = requests::permission(id.clone(), *request);
                    let options = request
                        .options
                        .iter()
                        .map(|option| option.option_id.clone())
                        .collect();
                    let open = Open::Permission { options, responder };
                    if self.open(id, open, cancelling) {
                        deliver(sender, TurnEvent::Permission(request)).await;
                    }
                }
                Some(Inbound::Elicitation(request, responder)) => {
                    let id = RequestId::from(responder.id());
                    let open = Open::Elicitation(responder);
                    match requests::elicitation(id.clone(), *request) {
                        Some(request) => {
                            if self.open(id, open, cancelling) {
                                deliver(sender, TurnEvent::Elicitation(request)).await;
                            }
                        }
                        None => open.interrupt(),
                    }
                }
                Some(Inbound::ElicitationComplete(elicitation_id)) => {
                    deliver(sender, TurnEvent::ElicitationComplete { elicitation_id }).await;
                }
                Some(Inbound::Child { session, update }) => {
                    if let Some(event) = updates::translate(*update) {
                        let session_id = session.to_string();
                        deliver(sender, TurnEvent::Child { session_id, event }).await;
                    }
                }
                Some(Inbound::Update(update)) => match *update {
                    schema::SessionUpdate::StateUpdate(schema::StateUpdate::Idle(idle))
                        if accepted =>
                    {
                        // O trabalho que segue depois do turno entra antes do fim.
                        if let Some(work) = idle.background {
                            let event = updates::background(work);
                            external::apply(content, event.clone());
                            deliver(sender, TurnEvent::External(event)).await;
                        }
                        return outcome(idle.stop_reason);
                    }
                    // Um `idle` antes da resposta ao prompt é o estado anterior da sessão, como o
                    // que o agente manda depois do `session/new`.
                    update => {
                        if let Some(event) = updates::translate(update) {
                            // As opções que o agente atualiza viram a config da sessão.
                            if let ExternalEvent::ConfigOptions(options) = &event {
                                lock(&self.state).config = options.clone();
                            }
                            external::apply(content, event.clone());
                            deliver(sender, TurnEvent::External(event)).await;
                        }
                    }
                },
            }
        }
    }

    /// Abre o pedido para quem chama responder. Durante o cancelamento, não há o que responder,
    /// e o pedido é interrompido na hora.
    fn open(&mut self, id: RequestId, open: Open, cancelling: bool) -> bool {
        if cancelling {
            open.interrupt();
            return false;
        }
        let cancellation = open.cancellation();
        let watched = id.clone();
        let watcher = self.withdrawals.spawn(async move {
            cancellation.cancelled().await;
            (watched, cancellation)
        });
        self.pending.open(id, open, watcher)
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
        if let Err(error) = self.process.connection.send_notification(cancel) {
            tracing::debug!("could not send session/cancel: {error}");
        }
        if let Err(error) = self.prompt_request.cancel() {
            tracing::debug!("could not send $/cancel_request: {error}");
        }
    }

    /// Fecha a sessão que não parou depois do `session/cancel`.
    fn send_close(&self) {
        let Some(route) = self.route.upgrade() else {
            return;
        };
        let close = schema::CloseSessionRequest::new(self.session.clone());
        let published = self
            .process
            .connection
            .prepare_request(close)
            .on_receiving_result(move |response| {
                let _ = route.send(Inbound::Closed(response));
                std::future::ready(Ok(()))
            });
        if let Err(error) = published {
            tracing::debug!("could not send session/close: {error}");
        }
    }
}

/// O fim do turno pelo motivo de parada do `idle` (G15): `end_turn`, `max_tokens` e `refusal`
/// passam direto, `max_turn_requests` vira `max_tokens`. Um `idle` sem motivo encerra o turno
/// como fim natural.
fn outcome(stop: Option<schema::StopReason>) -> Outcome {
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

/// Se o pedido falhou porque a conexão com o agente acabou.
fn is_disconnection(error: &acp::Error) -> bool {
    acp::is_connection_terminated(error) || acp::is_incoming_transport_closed(error)
}

/// Um erro que o agente informou no turno. O `-32000` é falta de login (G08).
fn agent_error(code: i32, message: &str) -> Failure {
    let category = if code == acp::ErrorCode::AUTH_REQUIRED.value() {
        FailureCategory::Authentication
    } else {
        FailureCategory::Unknown
    };
    Failure::new(category, format!("ACP error {code}: {message}"))
}

/// Por que um prompt não foi enviado.
fn refused_prompt(refusal: Refusal) -> Failure {
    let message = match refusal {
        Refusal::Busy => {
            "a sessão do agente ainda está trabalhando ou esperando uma ação da pessoa. \
             Nada foi enviado; tente de novo quando esse trabalho acabar."
        }
        Refusal::Ended => {
            "o processo do agente desta sessão já acabou. Nada foi enviado; abra a sessão de \
             novo para o agente subir outra vez."
        }
    };
    Failure::new(FailureCategory::Unknown, message)
}

/// Entrega um evento a quem consome.
async fn deliver(sender: &mpsc::Sender<TurnEvent>, event: TurnEvent) {
    if sender.send(event).await.is_err() {
        // O `closed` do `select!` de `run` encerra a task.
        std::future::pending::<()>().await;
    }
}
