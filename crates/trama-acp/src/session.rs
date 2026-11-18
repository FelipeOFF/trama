//! A sessão de uma thread no agente e os turnos dela.

use std::sync::Arc;

use agent_client_protocol as acp;
use agent_client_protocol::v2::schema;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use trama_core::external;
use trama_core::{ContentBlock, FailureCategory, StopReason};

use crate::agent::Shared;
use crate::routes::{Inbound, RouteId};
use crate::{Failure, Outcome, TurnEnd, TurnEvent, TurnStream, updates};

/// Quantos eventos esperam na fila quando quem consome lê mais devagar que o agente manda.
const BUFFER: usize = 64;

/// A sessão do agente para uma thread.
#[derive(Debug, Clone)]
pub struct Session {
    id: schema::SessionId,
    shared: Arc<Shared>,
}

impl Session {
    pub(crate) fn new(id: schema::SessionId, shared: Arc<Shared>) -> Self {
        Session { id, shared }
    }

    /// O id que o agente deu à sessão.
    pub fn id(&self) -> &str {
        &self.id.0
    }

    /// Manda o prompt e devolve o turno aos pedaços, até o `idle` do agente.
    ///
    /// Nada falha aqui: um prompt recusado ou a conexão que cai chegam no fim do stream, como
    /// falha. Quando `cancel` dispara, o agente recebe `session/cancel`, e o turno segue até o
    /// `idle` dele.
    ///
    /// Precisa ser chamado dentro de um runtime tokio.
    pub fn prompt(&self, text: impl Into<String>, cancel: CancellationToken) -> TurnStream {
        let (sender, events) = mpsc::channel(BUFFER);
        let (route, inbound) = mpsc::unbounded_channel();
        let route_id = self.shared.routes.open(self.id.clone(), route.clone());

        let request = schema::PromptRequest::new(
            self.id.clone(),
            vec![schema::ContentBlock::from(text.into())],
        );
        // A resposta entra na fila do turno na ordem do fio, junto dos updates: o que vem antes
        // dela é do estado anterior da sessão.
        let accepted = route.clone();
        let published = self
            .shared
            .connection
            .prepare_request(request)
            .on_receiving_result(move |response| {
                let _ = accepted.send(Inbound::Accepted(response));
                std::future::ready(Ok(()))
            });
        if let Err(error) = published {
            let _ = route.send(Inbound::Accepted(Err(error)));
        }
        drop(route);

        let turn = Turn {
            session: self.id.clone(),
            shared: self.shared.clone(),
            route_id,
            inbound,
            cancel,
        };
        tokio::spawn(turn.run(sender));
        TurnStream { events }
    }
}

/// Um turno aberto, lido numa task própria.
struct Turn {
    session: schema::SessionId,
    shared: Arc<Shared>,
    route_id: RouteId,
    inbound: mpsc::UnboundedReceiver<Inbound>,
    cancel: CancellationToken,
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
        self.shared.routes.close(&self.session, self.route_id);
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
        let mut cancelling = false;
        loop {
            let inbound = tokio::select! {
                biased;
                () = self.cancel.cancelled(), if !cancelling => {
                    cancelling = true;
                    self.send_cancel();
                    continue;
                }
                inbound = self.inbound.recv() => inbound,
            };
            match inbound {
                None => return Outcome::Failed(disconnected()),
                Some(Inbound::Accepted(Ok(_))) => accepted = true,
                Some(Inbound::Accepted(Err(error))) => return Outcome::Failed(refused(error)),
                Some(Inbound::Update(update)) => match *update {
                    schema::SessionUpdate::StateUpdate(schema::StateUpdate::Idle(idle))
                        if accepted =>
                    {
                        return outcome(idle.stop_reason);
                    }
                    // Um `idle` antes da resposta ao prompt é o estado anterior da sessão, como o
                    // que o agente manda depois do `session/new`.
                    update => {
                        if let Some(event) = updates::translate(update) {
                            external::apply(content, event.clone());
                            deliver(sender, TurnEvent::External(event)).await;
                        }
                    }
                },
            }
        }
    }

    fn send_cancel(&self) {
        let cancel = schema::CancelSessionNotification::new(self.session.clone());
        if let Err(error) = self.shared.connection.send_notification(cancel) {
            tracing::debug!("could not send session/cancel: {error}");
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
            let message = match stopped.error {
                Some(error) => format!("ACP error {}: {}", i32::from(error.code), error.message),
                None => "o turno do agente falhou sem detalhes do erro".to_owned(),
            };
            return Outcome::Failed(Failure::new(FailureCategory::Unknown, message));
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

/// A falha de um `session/prompt` que voltou com erro.
fn refused(error: acp::Error) -> Failure {
    if acp::is_connection_terminated(&error) || acp::is_incoming_transport_closed(&error) {
        return disconnected();
    }
    Failure::new(
        FailureCategory::Unknown,
        format!("ACP error {}: {}", error.code.value(), error.message),
    )
}

/// A falha de um turno que perdeu a conexão com o agente.
fn disconnected() -> Failure {
    Failure::new(
        FailureCategory::Unknown,
        "a conexão com o agente caiu no meio do turno",
    )
}

/// Entrega um evento a quem consome.
async fn deliver(sender: &mpsc::Sender<TurnEvent>, event: TurnEvent) {
    if sender.send(event).await.is_err() {
        // O `closed` do `select!` de `run` encerra a task.
        std::future::pending::<()>().await;
    }
}
