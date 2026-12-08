//! Uma rodada do turno de provider (H28): o stream de um request, com cada tool que ele pede
//! rodando desde que o input dela fecha (H14), e o que o turno faz depois.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::time::MissedTickBehavior;
use trama_core::{
    CompactionContent, ContentBlock, FailureCategory, StopReason, Timestamp, TokenUsage, Turn,
    TurnState,
};
use trama_db::{RequestRound, TurnReply};
use trama_extensions::HookCatalog;
use trama_llm::{
    CancellationToken, EventStream, Failure, Outcome, PromptCache, StreamEnd, StreamEvent,
};

use crate::environments::TurnEnvironments;
use crate::hook_mcp::HookMcp;
use crate::hook_model::HookModel;
use crate::hooks::{self, Hooks};
use crate::instruction_hooks::Loaded;
use crate::machine::MachineWatch;
use crate::model::TurnModel;
use crate::recorder::Recorder;
use crate::runtime::Inner;
use crate::skills::TurnSkills;
use crate::stream_redaction::{self, StreamRedaction};
use crate::thread_title::SentModel;
use crate::tools::{
    Calls, NestedInstructions, Pages, SettingsAccess, TerminalContext, TerminalSettings,
    ToolContext, ToolSet,
};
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
    /// Os membros do workspace virtual, numa thread na raiz dele (K33).
    pub members: Vec<trama_tools::path::Member>,
    /// Onde o terminal começa: o membro principal, num workspace virtual (K34).
    pub start: Option<PathBuf>,
    /// The projects attached to the thread (#150), which the tools reach by alias.
    pub attached: Vec<trama_tools::path::Member>,
    pub workspace_root: PathBuf,
    /// A raiz do workspace de onde vêm as settings da thread, se o banco a tem.
    pub settings_root: Option<PathBuf>,
    /// Os arquivos de instrução aninhados do turno (H16).
    pub instructions: NestedInstructions,
    /// Os arquivos de instrução que o prompt de sistema do turno leva, até a primeira rodada
    /// disparar o `InstructionsLoaded` deles.
    pub instruction_files: Vec<Loaded>,
    /// Se um limite de uso com horário de volta espera em `waiting` (D17).
    pub auto_resume: bool,
    /// O que as settings do workspace decidem nos comandos do terminal.
    pub terminal: TerminalSettings,
    /// As skills do turno, que a tool `skill` carrega.
    pub skills: TurnSkills,
    /// Os hooks que valem na rodada, relidos das settings a cada rodada (H53).
    pub hooks: Arc<HookCatalog>,
    /// Os tipos de hook sem suporte que o turno já avisou.
    pub hook_warnings: hooks::Warned,
    /// O MCP que os hooks veem, relido com as settings a cada rodada.
    pub mcp: HookMcp,
    /// O modelo pronto do turno, que responde aos hooks `prompt` sem `model` (I16).
    pub model: TurnModel,
    /// O cache do prompt dos requests de conversa, relido das settings a cada rodada (J13, J34).
    pub prompt_cache: Option<PromptCache>,
    /// Os ambientes do turno: o principal, os citados e a conexão com cada remoto (R05, R09).
    pub environments: Arc<TurnEnvironments>,
    /// A rodada em curso, a partir de 0, ou a última depois dela: o registro de uso dos pedidos que
    /// saem durante o turno, como os dos hooks `prompt`, leva essa rodada.
    pub round: Arc<AtomicU32>,
    /// O registro do turno no monitor da máquina, com o aviso que o agente ainda não recebeu.
    pub machine: Arc<MachineWatch>,
    /// As pastas que a thread varre e a base das edições externas dela (#128).
    pub external_edits: Arc<crate::external_edits::ExternalEdits>,
    /// Whether the person was told that the model does not read the turn's images (L40).
    pub images_noticed: AtomicBool,
    /// The subagent tools the turn started with (L108, L112), which it keeps for the whole turn.
    pub subagents: crate::subagents::TurnSubagents,
    /// The runtime that runs the turn, which `spawn_subthread` starts a child in (#184).
    pub runtime: Option<crate::runtime::WeakRuntime>,
}

impl TurnContext {
    /// O que as tools de uma rodada enxergam: a raiz do checkout, as saídas guardadas da thread,
    /// as instruções aninhadas, as settings da thread e um cancelamento próprio da rodada.
    fn tool_context(&self) -> ToolContext {
        ToolContext {
            workspace_root: self.workspace_root.clone(),
            root: self.root.clone(),
            members: self.members.clone(),
            start: self.start.clone(),
            attached: self.attached.clone(),
            attachment_files: Some(crate::attachments::folder(
                &self.inner.instance,
                self.turn.thread_id,
            )),
            pages: Pages::new(self.inner.db.clone(), self.turn.thread_id, self.turn.id),
            threads: Some(self.inner.db.clone()),
            instructions: self.instructions.clone(),
            cancel: CancellationToken::new(),
            terminal: TerminalContext {
                home: self.inner.home.clone(),
                temp: self.inner.temp_dir.clone(),
                settings: self.terminal,
                background: self.inner.background_terminals.then(|| {
                    crate::agent_terminals::BackgroundTerminals::new(
                        Arc::clone(&self.inner.terminals),
                        self.turn.thread_id,
                    )
                }),
            },
            settings: Some(SettingsAccess::new(
                Arc::clone(&self.inner),
                self.settings_root.clone(),
            )),
            skills: Some(self.skills.clone()),
            hooks: self.turn_hooks(),
            redactions: self.inner.redactions(),
            environments: Arc::clone(&self.environments),
            machine: Some(self.machine.notices()),
            isolation: Some(crate::isolation::tool::IsolationAccess {
                inner: Arc::clone(&self.inner),
                thread: self.turn.thread_id,
                events: self.events.clone(),
                settings_root: self.settings_root.clone(),
                runtime: self.runtime.clone(),
            }),
            external_edits: Some(Arc::clone(&self.external_edits)),
        }
    }

    /// Os hooks que valem na rodada, na sessão da thread; `None` sem nenhum hook.
    pub fn turn_hooks(&self) -> Option<Hooks> {
        let model = HookModel::new(
            Arc::clone(&self.inner),
            self.settings_root.clone(),
            self.turn.thread_id,
            self.turn.model.clone(),
            SentModel::Ready(self.model.clone()),
        )
        .in_turn(self.turn.id, Arc::clone(&self.round));
        Hooks::new(
            &self.inner,
            Arc::clone(&self.hooks),
            self.turn.thread_id,
            self.root.clone(),
            self.events.clone(),
            Arc::clone(&self.hook_warnings),
        )
        .map(|hooks| {
            hooks
                .with_mcp(self.mcp.clone())
                .with_model(&model)
                .in_child_of(self.subagents.parent())
        })
    }

    /// A rodada em curso no registro de uso.
    pub fn request_round(&self) -> RequestRound {
        RequestRound {
            turn: self.turn.id,
            index: self.round.load(Ordering::Relaxed),
        }
    }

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
    /// O provider avisou um limite de uso com horário de volta, e a retomada automática está
    /// ligada (D17): o turno espera até `resume_at` com esta resposta, que guarda da tentativa só
    /// as tool calls, como num retry (H14), e a rodada seguinte parte do transcript.
    Wait {
        resume_at: Timestamp,
        reply: TurnReply,
    },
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
    /// O uso de cada tentativa que o provider mediu até aqui, na ordem.
    attempts: crate::usage::Attempts,
    /// Se a tentativa em curso já informou uso: sem isso, a última medida é de uma descartada.
    current_measured: bool,
    /// A compactação nativa que a tentativa em curso recebeu.
    compacted: Option<CompactionContent>,
    /// O redator do texto do stream, antes do evento ao consumidor e da resposta gravada.
    redaction: StreamRedaction,
}

impl<'a> Round<'a> {
    pub fn new(context: &'a TurnContext) -> Self {
        Self {
            context,
            recorder: Recorder::new(context.inner.db.clone(), &context.turn),
            calls: Calls::new(Arc::clone(&context.tools), context.tool_context()),
            attempts: crate::usage::Attempts::default(),
            current_measured: false,
            compacted: None,
            redaction: StreamRedaction::new(context.inner.redactions()),
        }
    }

    /// A compactação nativa que a última tentativa da rodada recebeu.
    pub const fn take_compacted(&mut self) -> Option<CompactionContent> {
        self.compacted.take()
    }

    /// O uso de cada tentativa da rodada que o provider mediu, na ordem: o que o fim do stream
    /// informou ou, sem fim, o das tentativas descartadas até ali.
    pub const fn attempts(&self) -> &crate::usage::Attempts {
        &self.attempts
    }

    /// O uso da tentativa que valeu, a última, quando o provider o informou nela.
    pub fn valid_attempt(&self) -> Option<TokenUsage> {
        self.current_measured
            .then(|| self.attempts.tokens.last().copied())
            .flatten()
    }

    /// Segue o stream da rodada até o fim e espera as tools que ele pediu.
    pub async fn run(&mut self, stream: EventStream) -> Result<RoundEnd, RuntimeError> {
        let result = self.run_inner(stream).await;
        if result.is_err() {
            self.calls.cancel().await;
        }
        result
    }

    async fn run_inner(&mut self, mut stream: EventStream) -> Result<RoundEnd, RuntimeError> {
        let followed = self.follow(&mut stream).await;
        self.attempts.metered_api = stream.metered_api();
        drop(stream);
        let end = match followed? {
            Followed::End(end) => end,
            Followed::Retry { attempt, wait } => {
                self.stop_tools().await?;
                self.recorder.keep_finished().await?;
                return Ok(RoundEnd::Retry { attempt, wait });
            }
        };
        self.attempts.tokens.clone_from(&end.attempts);
        if matches!(end.outcome, Outcome::Completed { .. }) && !self.calls.is_empty() {
            self.recorder.finish_reply(end.content).await?;
            return self.wait_tools().await;
        }
        if matches!(end.outcome, Outcome::Cancelled) {
            self.cancel_tools().await?;
        } else {
            self.stop_tools().await?;
        }
        let completed = matches!(end.outcome, Outcome::Completed { .. });
        let state = end_state(end.outcome, self.context.auto_resume);
        if let TurnState::Waiting { resume_at } = state {
            let kept = if self.calls.is_empty() {
                Vec::new()
            } else {
                self.recorder.finished()
            };
            let reply = self.recorder.closing(kept);
            return Ok(RoundEnd::Wait { resume_at, reply });
        }
        let content = if completed {
            end.content
        } else {
            // O parcial não guarda o começo de um segredo que o stream não chegou a mostrar.
            stream_redaction::partial(&self.context.inner.redactions(), end.content)
        };
        Ok(RoundEnd::Close {
            state,
            reply: Some(self.recorder.closing(content)),
        })
    }

    /// Lê o stream até o fim: repassa cada pedaço em eventos, grava o parcial a cada intervalo e
    /// no fim de cada bloco, e começa cada tool assim que o input dela fecha.
    ///
    /// Uma nova tentativa do provider depois de alguma tool começar não é seguida: o request dela
    /// não traz as tools da tentativa que falhou. Sair daqui descarta o stream, e o provider
    /// desiste dela.
    async fn follow(&mut self, stream: &mut EventStream) -> Result<Followed, RuntimeError> {
        let mut batch = tokio::time::interval(self.context.inner.flush_interval);
        batch.set_missed_tick_behavior(MissedTickBehavior::Delay);
        batch.reset();
        loop {
            tokio::select! {
                event = stream.next() => {
                    let event = event
                        .unwrap_or_else(|| StreamEvent::End(lost_end(self.attempts.tokens.clone())));
                    for event in self.redaction.apply(event) {
                        if let Some(followed) = self.receive(event).await? {
                            return Ok(followed);
                        }
                    }
                }
                finished = self.calls.next(), if self.calls.is_running() => {
                    self.calls.keep(finished).await;
                    self.record_results().await?;
                }
                _ = batch.tick() => self.recorder.flush().await?,
            }
        }
    }

    /// Segue um evento já redigido do stream: o fim e a nova tentativa depois de pedir tools
    /// param de seguir.
    async fn receive(&mut self, event: StreamEvent) -> Result<Option<Followed>, RuntimeError> {
        match event {
            StreamEvent::End(end) => Ok(Some(Followed::End(end))),
            StreamEvent::Retrying {
                attempt,
                wait,
                failure,
                usage,
            } if !self.calls.is_empty() => {
                self.attempts.tokens.extend(usage);
                self.context.notify(retrying(attempt, wait, failure));
                Ok(Some(Followed::Retry { attempt, wait }))
            }
            event => {
                self.apply(event).await?;
                Ok(None)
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
                self.record_placed().await?;
            }
            StreamEvent::Retrying {
                attempt,
                wait,
                failure,
                usage,
            } => {
                self.attempts.tokens.extend(usage);
                self.current_measured = false;
                self.compacted = None;
                self.context.notify(retrying(attempt, wait, failure));
            }
            StreamEvent::Usage(_) => self.current_measured = true,
            StreamEvent::Compacted { index, native } => {
                self.compacted = Some(CompactionContent::Native {
                    native,
                    response_prefix: self.recorder.prefix_len(index),
                });
            }
            _ => {}
        }
        Ok(())
    }

    /// Grava em qual ambiente cada chamada que começou roda (R15).
    async fn record_placed(&mut self) -> Result<(), RuntimeError> {
        let placed = self.calls.take_placed();
        if placed.is_empty() {
            return Ok(());
        }
        let turn = self.context.turn.id;
        self.context
            .inner
            .db
            .run(move |db| {
                for call in &placed {
                    db.record_tool_environment(turn, &call.call_id, &call.environment)?;
                }
                Ok(())
            })
            .await
    }

    /// Espera as tools que ainda rodam, gravando o resultado de cada uma quando ela termina.
    async fn wait_tools(&mut self) -> Result<RoundEnd, RuntimeError> {
        while self.calls.is_running() {
            tokio::select! {
                finished = self.calls.next() => {
                    self.calls.keep(finished).await;
                    self.record_results().await?;
                }
                () = self.context.cancel.cancelled() => {
                    self.cancel_tools().await?;
                    return Ok(RoundEnd::Close { state: TurnState::Cancelled, reply: None });
                }
            }
        }
        if self.calls.halted() {
            // O `continue: false` de um hook para o agente depois das tools, sem outro request.
            return Ok(RoundEnd::Close {
                state: TurnState::Completed {
                    stop: StopReason::ToolUse,
                },
                reply: None,
            });
        }
        Ok(RoundEnd::Tools)
    }

    /// Cancela as tools que ainda rodam com o turno e grava a saída de cada uma, com a de
    /// cancelamento nas que não tinham terminado (H22).
    async fn cancel_tools(&mut self) -> Result<(), RuntimeError> {
        self.calls.cancel().await;
        self.record_results().await
    }

    /// Derruba as tools que ainda rodam, sem saída, e grava as que terminaram.
    async fn stop_tools(&mut self) -> Result<(), RuntimeError> {
        self.calls.abort().await;
        self.record_results().await
    }

    /// Records the results and timings of the calls together (#137).
    async fn record_results(&mut self) -> Result<(), RuntimeError> {
        let durations = self.calls.take_durations();
        let recorded = self
            .recorder
            .results(self.calls.results(), durations.clone())
            .await?;
        let Some(message) = recorded else {
            return Ok(());
        };
        let mut durations: std::collections::HashMap<_, _> = durations.into_iter().collect();
        for block in message.content {
            if let ContentBlock::ToolResult {
                tool_use_id,
                content,
                is_error,
            } = block
                && let Some(duration_ms) = durations.remove(&tool_use_id)
            {
                self.context.notify(TurnEvent::ToolFinished {
                    id: tool_use_id,
                    content,
                    is_error,
                    duration_ms,
                });
            }
        }
        Ok(())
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

/// O fim de um stream que acabou sem o fim, como o de uma task do provider que caiu, com o uso das
/// tentativas que já tinham terminado.
fn lost_end(attempts: Vec<TokenUsage>) -> StreamEnd {
    let failure = Failure::new(FailureCategory::Internal, None, "o stream parou sem o fim");
    StreamEnd {
        outcome: Outcome::Failed(failure),
        content: Vec::new(),
        usage: attempts.iter().copied().reduce(TokenUsage::plus),
        attempts,
    }
}

/// O estado em que o turno fica com o fim do stream. Um limite de uso com horário de volta espera
/// até ele quando a retomada automática está ligada, e falha com o horário quando não está (D17).
fn end_state(outcome: Outcome, auto_resume: bool) -> TurnState {
    match outcome {
        Outcome::Failed(failure) if failure.category == FailureCategory::RateLimited => {
            TurnState::after_usage_limit(failure.resume_at, auto_resume, failure.api_error())
        }
        outcome => final_state(outcome),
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
