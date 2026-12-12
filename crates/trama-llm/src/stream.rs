//! O stream de eventos e a task que lê a resposta do provider.
//!
//! Cada adapter abre uma [`Attempt`], que lê um request até o fim, passo a passo. A task de
//! [`spawn`] repassa os eventos a quem consome, guarda o que chegou e emite o fim: concluído,
//! cancelado ou com falha.

use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::task::{Context, Poll};

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use trama_core::{FailureCategory, StopReason};

use crate::content::Partial;
use crate::retry::{self, Next, Transient};
use crate::sse::{SseEvent, SseParser};
use crate::{Failure, Outcome, RetryPolicy, StreamEvent};

/// Quantos eventos esperam na fila quando quem consome lê mais devagar que a rede.
const BUFFER: usize = 64;

/// A resposta de um provider aos pedaços.
///
/// O último item é sempre um [`StreamEvent::End`]; depois dele o stream acaba. Descartar o
/// stream descarta a conexão.
#[derive(Debug)]
pub struct EventStream {
    events: mpsc::Receiver<StreamEvent>,
    metered_api: Option<Arc<AtomicBool>>,
}

impl EventStream {
    /// O próximo evento, ou `None` depois do fim.
    pub async fn next(&mut self) -> Option<StreamEvent> {
        self.events.recv().await
    }

    /// Se uma fonte de assinatura abriu este stream pela API cobrada por uso, após o primeiro
    /// evento. A escolha vale também para os retries que o stream repassa.
    pub fn metered_api(&self) -> bool {
        self.metered_api
            .as_ref()
            .is_some_and(|metered| metered.load(Ordering::Relaxed))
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
pub enum Step {
    /// Um evento para quem consome; nunca [`StreamEvent::End`].
    Event(StreamEvent),
    /// O provider terminou a resposta.
    Completed(StopReason),
    /// A tentativa falhou.
    Failed(Failure),
}

/// Um request ao provider, lido passo a passo. Depois de um passo final, não é lido mais.
pub trait Attempt: Send {
    fn next(&mut self) -> impl Future<Output = Step> + Send;
}

/// Lê numa task própria as tentativas que `open` abrir e devolve o stream dos eventos.
///
/// Uma tentativa que falha com um erro temporário é descartada e `open` abre outra depois da
/// espera da política, com um [`StreamEvent::Retrying`] antes da espera.
pub fn spawn<A, F, O>(
    cancel: CancellationToken,
    policy: RetryPolicy,
    retries: u32,
    open: O,
) -> EventStream
where
    A: Attempt + 'static,
    F: Future<Output = Result<A, Failure>> + Send + 'static,
    O: FnMut() -> F + Send + 'static,
{
    spawn_with(cancel, policy, retries, retry::no_more, open)
}

/// Como [`spawn`], repetindo também as falhas que `transient` aceita.
pub fn spawn_with<A, F, O>(
    cancel: CancellationToken,
    policy: RetryPolicy,
    retries: u32,
    transient: Transient,
    open: O,
) -> EventStream
where
    A: Attempt + 'static,
    F: Future<Output = Result<A, Failure>> + Send + 'static,
    O: FnMut() -> F + Send + 'static,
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
            outcome = run(policy, retries, transient, open, &mut partial, &sender) => outcome,
        };
        let _ = sender.send(StreamEvent::End(partial.finish(outcome))).await;
    });
    EventStream {
        events,
        metered_api: None,
    }
}

/// Repassa o stream que `open` abrir, como o de um adapter escolhido depois de uma consulta.
///
/// Quando `open` falha, o stream termina com a falha, sem blocos; cancelar antes de ele abrir
/// termina como cancelado. Depois de aberto, o fim é o do stream repassado.
pub fn forward<F>(cancel: CancellationToken, open: F) -> EventStream
where
    F: Future<Output = Result<EventStream, Failure>> + Send + 'static,
{
    forward_billed(
        cancel,
        async move { open.await.map(|stream| (stream, false)) },
    )
}

/// Como [`forward`], quando a escolha do backend também decide a forma de cobrança.
pub fn forward_billed<F>(cancel: CancellationToken, open: F) -> EventStream
where
    F: Future<Output = Result<(EventStream, bool), Failure>> + Send + 'static,
{
    let (sender, events) = mpsc::channel(BUFFER);
    let metered_api = Arc::new(AtomicBool::new(false));
    let billing = Arc::clone(&metered_api);
    tokio::spawn(async move {
        let opened = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(Outcome::Cancelled),
            () = sender.closed() => return,
            opened = open => opened.map_err(Outcome::Failed),
        };
        let mut inner = match opened {
            Ok((inner, metered)) => {
                billing.store(metered, Ordering::Relaxed);
                inner
            }
            Err(outcome) => {
                let end = Partial::default().finish(outcome);
                let _ = sender.send(StreamEvent::End(end)).await;
                return;
            }
        };
        loop {
            let event = tokio::select! {
                // Descartar o stream de dentro fecha a conexão dele.
                () = sender.closed() => return,
                event = inner.next() => event,
            };
            let Some(event) = event else {
                return;
            };
            if sender.send(event).await.is_err() {
                return;
            }
        }
    });
    EventStream {
        events,
        metered_api: Some(metered_api),
    }
}

/// As tentativas até o fim: concluída, ou com a falha que a política não repete.
async fn run<A, F>(
    policy: RetryPolicy,
    mut retries: u32,
    transient: Transient,
    mut open: impl FnMut() -> F,
    partial: &mut Partial,
    sender: &mpsc::Sender<StreamEvent>,
) -> Outcome
where
    A: Attempt,
    F: Future<Output = Result<A, Failure>>,
{
    loop {
        let failure = match attempt(open(), partial, sender).await {
            Ok(stop) => return Outcome::Completed { stop },
            Err(failure) => failure,
        };
        let (wait, failure) = match policy.next(failure, retries, transient) {
            Next::Retry { wait, failure } => (wait, failure),
            Next::End(failure) => return Outcome::Failed(failure),
        };
        retries += 1;
        // A resposta da próxima tentativa substitui o parcial desta (F21); o uso fica (F32).
        let usage = partial.discard();
        let notice = StreamEvent::Retrying {
            attempt: retries,
            wait,
            failure,
            usage,
        };
        deliver(sender, notice).await;
        tokio::time::sleep(wait).await;
    }
}

/// Uma tentativa até o passo final.
async fn attempt<A: Attempt>(
    open: impl Future<Output = Result<A, Failure>>,
    partial: &mut Partial,
    sender: &mpsc::Sender<StreamEvent>,
) -> Result<StopReason, Failure> {
    let mut attempt = open.await?;
    loop {
        match attempt.next().await {
            Step::Event(event) => deliver(sender, partial.apply(event)).await,
            Step::Completed(stop) => return Ok(stop),
            Step::Failed(failure) => return Err(failure),
        }
    }
}

/// Entrega um evento a quem consome.
async fn deliver(sender: &mpsc::Sender<StreamEvent>, event: StreamEvent) {
    if sender.send(event).await.is_err() {
        // O `closed` do `select!` encerra a task.
        std::future::pending::<()>().await;
    }
}

/// Traduz os eventos SSE de uma API em passos.
pub trait SseMapper: Send {
    /// Os passos que um evento SSE produz.
    fn map(&mut self, event: SseEvent, steps: &mut VecDeque<Step>);
    /// O passo quando o corpo acaba sem o evento final da API.
    fn end_of_body(&mut self) -> Step;
}

/// Uma tentativa que lê um corpo SSE.
pub struct SseAttempt<M> {
    response: reqwest::Response,
    parser: SseParser,
    mapper: M,
    steps: VecDeque<Step>,
}

impl<M: SseMapper> SseAttempt<M> {
    pub(crate) fn new(response: reqwest::Response, mapper: M) -> Self {
        Self {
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
pub fn network(error: &reqwest::Error) -> Failure {
    Failure::new(
        FailureCategory::Network,
        None,
        format!("falha de rede: {error}"),
    )
}
