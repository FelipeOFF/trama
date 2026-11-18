//! Uma rodada do turno de provider (H28): o stream de um request, com cada tool que ele pede
//! rodando desde que o input dela fecha (H14), e o que o turno faz depois.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use trama_core::{FailureCategory, NativeCompaction, TokenUsage, Turn, TurnState};
use trama_db::TurnReply;
use trama_llm::{CancellationToken, EventStream, Failure, Outcome, StreamEnd, StreamEvent};

use crate::recorder::Recorder;
use crate::runtime::Inner;
use crate::tools::{Calls, ToolSet};
use crate::{RuntimeError, TurnEvent};

/// O que as rodadas de um turno dividem.
pub struct TurnContext {
    pub inner: Arc<Inner>,
    pub turn: Turn,
    pub cancel: CancellationToken,
    pub events: mpsc::UnboundedSender<TurnEvent>,
    pub tools: Arc<ToolSet>,
    /// A raiz do checkout da thread.
    pub root: PathBuf,
}

impl TurnContext {
    /// Manda o evento a quem acompanha o turno. Quem consome pode ter parado de ler; o turno
    /// segue.
    pub fn notify(&self, event: TurnEvent) {
        let _ = self.events.send(event);
    }
}

/// O que o turno faz depois da rodada.
#[derive(Debug)]
pub enum RoundEnd {
    /// O modelo pediu tools e todas terminaram, com os resultados gravados: a próxima rodada
    /// parte do transcript.
    Tools,
    /// A tentativa falhou depois de pedir tools, e o provider ia refazer o request depois da
    /// espera. As tools que terminaram ficam no transcript, as que rodavam foram canceladas, e a
    /// tentativa nova parte do transcript depois da espera (H14).
    Retry { attempt: u32, wait: Duration },
    /// O turno termina com este estado e esta resposta.
    Close {
        state: TurnState,
        reply: Option<TurnReply>,
    },
}

/// Como o stream de uma tentativa parou.
enum Followed {
    /// O stream terminou.
    End(StreamEnd),
    /// A tentativa falhou depois de pedir tools e vai ser refeita depois da espera.
    Retry { attempt: u32, wait: Duration },
}

/// Uma rodada em andamento.
pub struct Round<'a> {
    context: &'a TurnContext,
    recorder: Recorder,
    calls: Calls,
    /// O uso do stream até aqui, com o das tentativas descartadas dentro dele.
    usage: Option<TokenUsage>,
    /// A compactação nativa que a tentativa em curso recebeu.
    compacted: Option<NativeCompaction>,
}

impl<'a> Round<'a> {
    pub fn new(context: &'a TurnContext) -> Self {
        Self {
            context,
            recorder: Recorder::new(context.inner.db.clone(), &context.turn),
            calls: Calls::new(Arc::clone(&context.tools), context.root.clone()),
            usage: None,
            compacted: None,
        }
    }

    /// A compactação nativa que a última tentativa da rodada recebeu.
    pub const fn take_compacted(&mut self) -> Option<NativeCompaction> {
        self.compacted.take()
    }

    /// O uso de tokens da rodada.
    pub const fn usage(&self) -> Option<TokenUsage> {
        self.usage
    }

    /// Segue o stream da rodada até o fim e espera as tools que ele pediu.
    pub async fn run(&mut self, stream: EventStream) -> Result<RoundEnd, RuntimeError> {
        let end = match self.follow(stream).await? {
            Followed::End(end) => end,
            Followed::Retry { attempt, wait } => {
                self.stop_tools().await?;
                self.recorder.keep_finished().await?;
                return Ok(RoundEnd::Retry { attempt, wait });
            }
        };
        self.usage = end.usage;
        if matches!(end.outcome, Outcome::Completed { .. }) && !self.calls.is_empty() {
            self.recorder.finish_reply(end.content).await?;
            return self.wait_tools().await;
        }
        self.stop_tools().await?;
        Ok(RoundEnd::Close {
            state: final_state(end.outcome),
            reply: Some(self.recorder.closing(end.content)),
        })
    }

    /// Lê o stream até o fim: repassa cada pedaço em eventos, grava o parcial a cada intervalo e
    /// no fim de cada bloco, e começa cada tool assim que o input dela fecha.
    ///
    /// Uma nova tentativa do provider depois de alguma tool começar não é seguida: o request dela
    /// não traz as tools da tentativa que falhou. Sair daqui descarta o stream, e o provider
    /// desiste dela.
    async fn follow(&mut self, mut stream: EventStream) -> Result<Followed, RuntimeError> {
        let mut batch = tokio::time::interval(self.context.inner.flush_interval);
        batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
        batch.reset();
        loop {
            tokio::select! {
                event = stream.next() => match event {
                    Some(StreamEvent::End(end)) => return Ok(Followed::End(end)),
                    Some(StreamEvent::Retrying { attempt, wait, failure })
                        if !self.calls.is_empty() =>
                    {
                        self.context.notify(retrying(attempt, wait, failure));
                        return Ok(Followed::Retry { attempt, wait });
                    }
                    Some(event) => self.apply(event).await?,
                    None => return Ok(Followed::End(lost_end())),
                },
                () = self.calls.finish_next(), if self.calls.is_running() => {
                    self.recorder.results(self.calls.results()).await?;
                }
                _ = batch.tick() => self.recorder.flush().await?,
            }
        }
    }

    async fn apply(&mut self, event: StreamEvent) -> Result<(), RuntimeError> {
        self.recorder.apply(&event);
        if self.recorder.closed_block {
            self.recorder.flush().await?;
        }
        match event {
            StreamEvent::Text { index, text } => {
                self.context.notify(TurnEvent::Text { index, text });
            }
            StreamEvent::Thinking { index, text } => {
                self.context.notify(TurnEvent::Thinking { index, text });
            }
            StreamEvent::ToolUseDone {
                index,
                id,
                name,
                input,
            } => {
                let started = self.calls.start(index, &id, &name, input);
                self.context.notify(started);
            }
            StreamEvent::Retrying {
                attempt,
                wait,
                failure,
            } => {
                self.compacted = None;
                self.context.notify(retrying(attempt, wait, failure));
            }
            StreamEvent::Compacted(native) => self.compacted = Some(native),
            StreamEvent::Usage(usage) => self.usage = Some(usage),
            _ => {}
        }
        Ok(())
    }

    /// Espera as tools que ainda rodam, gravando o resultado de cada uma quando ela termina.
    async fn wait_tools(&mut self) -> Result<RoundEnd, RuntimeError> {
        while self.calls.is_running() {
            tokio::select! {
                () = self.calls.finish_next() => {
                    self.recorder.results(self.calls.results()).await?;
                }
                () = self.context.cancel.cancelled() => {
                    self.stop_tools().await?;
                    return Ok(RoundEnd::Close { state: TurnState::Cancelled, reply: None });
                }
            }
        }
        Ok(RoundEnd::Tools)
    }

    /// Cancela as tools que ainda rodam e grava as que terminaram.
    async fn stop_tools(&mut self) -> Result<(), RuntimeError> {
        self.calls.abort();
        self.recorder.results(self.calls.results()).await
    }
}

/// O aviso de que o request vai ser refeito: o que a tentativa mandou foi descartado (F21).
fn retrying(attempt: u32, wait: Duration, failure: Failure) -> TurnEvent {
    TurnEvent::Retrying {
        attempt,
        wait,
        category: failure.category,
        message: failure.message,
    }
}

/// O fim de um stream que acabou sem o fim, como o de uma task do provider que caiu.
fn lost_end() -> StreamEnd {
    let failure = Failure::new(FailureCategory::Internal, None, "o stream parou sem o fim");
    StreamEnd {
        outcome: Outcome::Failed(failure),
        content: Vec::new(),
        usage: None,
    }
}

/// O estado final do turno para o fim do stream.
pub fn final_state(outcome: Outcome) -> TurnState {
    match outcome {
        Outcome::Completed { stop } => TurnState::Completed { stop },
        Outcome::Cancelled => TurnState::Cancelled,
        Outcome::Failed(failure) => TurnState::Failed {
            category: failure.category,
            message: failure.api_error(),
            resume_at: failure.resume_at,
        },
    }
}
