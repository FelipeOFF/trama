//! O stream de eventos e a task que lê a resposta do provider.
//!
//! Cada adapter abre uma [`Attempt`], que lê um request até o fim, passo a passo. A task de
//! [`spawn`] repassa os eventos a quem consome, guarda o que chegou e emite o fim: concluído,
//! cancelado ou com falha.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, StopReason};

use crate::content::Partial;
use crate::sse::{SseEvent, SseParser};
use crate::{Failure, Outcome, StreamEvent};

/// Quantos eventos esperam na fila quando quem consome lê mais devagar que a rede.
const BUFFER: usize = 64;

/// A resposta de um provider aos pedaços.
///
/// O último item é sempre um [`StreamEvent::End`]; depois dele o stream acaba. Descartar o
/// stream descarta a conexão.
#[derive(Debug)]
pub struct EventStream {
    events: mpsc::Receiver<StreamEvent>,
}

impl EventStream {
    /// O próximo evento, ou `None` depois do fim.
    pub async fn next(&mut self) -> Option<StreamEvent> {
        self.events.recv().await
    }
}

impl futures_core::Stream for EventStream {
    type Item = StreamEvent;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<StreamEvent>> {
        self.events.poll_recv(cx)
    }
}

/// Um passo de uma tentativa.
#[derive(Debug)]
pub(crate) enum Step {
    /// Um evento para quem consome; nunca [`StreamEvent::End`].
    Event(StreamEvent),
    /// O provider terminou a resposta.
    Completed(StopReason),
    /// A tentativa falhou.
    Failed(Failure),
}

/// Um request ao provider, lido passo a passo. Depois de um passo final, não é lido mais.
pub(crate) trait Attempt: Send {
    fn next(&mut self) -> impl Future<Output = Step> + Send;
}

/// Lê a tentativa que `open` abrir numa task própria e devolve o stream dos eventos.
pub(crate) fn spawn<A, F>(cancel: CancellationToken, open: F) -> EventStream
where
    A: Attempt + 'static,
    F: Future<Output = Result<A, Failure>> + Send + 'static,
{
    let (sender, events) = mpsc::channel(BUFFER);
    tokio::spawn(async move {
        let mut partial = Partial::default();
        let outcome = tokio::select! {
            biased;
            // Descartar a tentativa fecha a conexão, sem chamada de abort ao provider (F07).
            () = cancel.cancelled() => Outcome::Cancelled,
            // Quem consumia descartou o stream: não há a quem entregar o fim.
            () = sender.closed() => return,
            outcome = run(open, &mut partial, &sender) => outcome,
        };
        let _ = sender.send(StreamEvent::End(partial.finish(outcome))).await;
    });
    EventStream { events }
}

async fn run<A: Attempt>(
    open: impl Future<Output = Result<A, Failure>>,
    partial: &mut Partial,
    sender: &mpsc::Sender<StreamEvent>,
) -> Outcome {
    let mut attempt = match open.await {
        Ok(attempt) => attempt,
        Err(failure) => return Outcome::Failed(failure),
    };
    loop {
        match attempt.next().await {
            Step::Event(event) => {
                partial.apply(&event);
                if sender.send(event).await.is_err() {
                    // O `closed` do `select!` encerra a task.
                    std::future::pending::<()>().await;
                }
            }
            Step::Completed(stop) => return Outcome::Completed { stop },
            Step::Failed(failure) => return Outcome::Failed(failure),
        }
    }
}

/// Traduz os eventos SSE de uma API em passos.
pub(crate) trait SseMapper: Send {
    /// Os passos que um evento SSE produz.
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>);
    /// O passo quando o corpo acaba sem o evento final da API.
    fn end_of_body(&mut self) -> Step;
}

/// Uma tentativa que lê um corpo SSE.
pub(crate) struct SseAttempt<M> {
    response: reqwest::Response,
    parser: SseParser,
    mapper: M,
    steps: VecDeque<Step>,
}

impl<M: SseMapper> SseAttempt<M> {
    pub(crate) fn new(response: reqwest::Response, mapper: M) -> Self {
        SseAttempt {
            response,
            parser: SseParser::default(),
            mapper,
            steps: VecDeque::new(),
        }
    }
}

impl<M: SseMapper> Attempt for SseAttempt<M> {
    async fn next(&mut self) -> Step {
        loop {
            if let Some(step) = self.steps.pop_front() {
                return step;
            }
            match self.response.chunk().await {
                Ok(Some(bytes)) => {
                    for event in self.parser.push(&bytes) {
                        self.mapper.map(event, &mut self.steps);
                    }
                }
                Ok(None) => return self.mapper.end_of_body(),
                Err(error) => return Step::Failed(network(&error)),
            }
        }
    }
}

/// A falha de um erro de rede ou de stream.
pub(crate) fn network(error: &reqwest::Error) -> Failure {
    Failure {
        category: FailureCategory::Network,
        status: None,
        message: format!("falha de rede: {error}"),
    }
}
