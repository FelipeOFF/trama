//! O executor das chamadas de tool de uma tentativa (H14): cada chamada roda numa task própria
//! assim que o input dela fecha, em paralelo e sem limite, e os resultados saem na ordem dos
//! `tool_use`, não na de término. Uma saída maior que uma página fica guardada em páginas, e o
//! resultado leva a primeira, ou a última numa saída que cresce com o tempo, como a do terminal
//! (H12).
//! O cancelamento do turno dá a cada chamada que roda a saída de
//! cancelamento (H22); o de uma tentativa refeita as derruba sem saída.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::Value;
use tokio::task::{AbortHandle, JoinError, JoinSet};
use trama_core::ContentBlock;
use trama_llm::CancellationToken;

use super::{INTERRUPTED, Tool, ToolContext, ToolFuture, ToolOutput, ToolSet, hooked};
use crate::environments::TurnEnvironment;
use crate::{TurnEvent, instruction_hooks};

/// As chamadas de uma tentativa, pelo índice do bloco `tool_use` na resposta.
///
/// Descartar o executor cancela as chamadas que ainda rodam.
pub struct Calls {
    tools: Arc<ToolSet>,
    context: ToolContext,
    running: JoinSet<(usize, ToolOutput)>,
    calls: BTreeMap<usize, Call>,
    /// O ambiente de cada chamada que começou e ainda não foi gravado.
    placed: Vec<Placed>,
}

/// Em qual ambiente uma chamada roda.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Placed {
    /// O id da chamada, o do bloco `tool_use`.
    pub call_id: String,
    /// O nome do ambiente, como `localmachine` ou `vps`.
    pub environment: String,
}

#[derive(Debug)]
struct Call {
    id: String,
    output: Option<ToolOutput>,
    edits_files: bool,
    /// Como uma saída longa fica guardada em páginas: `None` quando a tool não pagina, ou se o
    /// modelo recebe a última página no lugar da primeira.
    paging: Option<bool>,
    task: AbortHandle,
    /// When the call started, and how long it ran once it ended (#137).
    started: Instant,
    duration: Option<Duration>,
    /// Whether the duration was already handed to be recorded.
    timed: bool,
}

impl Calls {
    /// O executor das tools de `tools`, que rodam no contexto do turno.
    pub fn new(tools: Arc<ToolSet>, context: ToolContext) -> Self {
        Self {
            tools,
            context,
            running: JoinSet::new(),
            calls: BTreeMap::new(),
            placed: Vec::new(),
        }
    }

    /// Começa a chamada do bloco `index`, com o input completo, e devolve o evento que a anuncia.
    pub fn start(&mut self, index: usize, id: &str, name: &str, input: Value) -> TurnEvent {
        let (summary, run, paging, edits_files): (String, ToolFuture, Option<bool>, bool) =
            if let Some(tool) = self.tools.get(name) {
                // O resumo, como o comando do terminal, sai redigido no evento e no stderr.
                let summary = self
                    .context
                    .redactions
                    .text(&tool.summary(&input))
                    .into_owned();
                let environment = if tool.runs_in_environments() {
                    self.context.environments.resolve(&input).ok()
                } else {
                    Some(TurnEnvironment::Local)
                };
                if let Some(environment) = &environment {
                    self.placed.push(Placed {
                        call_id: id.to_owned(),
                        environment: environment.name().to_owned(),
                    });
                }
                let remote = environment
                    .filter(|environment| *environment != TurnEnvironment::Local)
                    .map(|environment| environment.name().to_owned());
                let run = match self.context.hooks.clone() {
                    Some(hooks) => hooked::call(
                        hooks,
                        Arc::clone(tool),
                        hooked::Called {
                            name: name.to_owned(),
                            id: id.to_owned(),
                            environment: remote,
                        },
                        input,
                        self.context.clone(),
                    ),
                    None => execution(tool.as_ref(), input, self.context.clone()),
                };
                let paging = tool.pages_long_output().then(|| tool.latest_page_first());
                (summary, run, paging, tool.edits_files())
            } else {
                let missing = ToolOutput::error(format!("There is no tool named `{name}`."));
                (String::new(), Box::pin(async move { missing }), None, false)
            };
        let task = self.running.spawn(
            crate::redaction::CURRENT.scope(self.context.redactions.clone(), async move {
                (index, run.await)
            }),
        );
        let call = Call {
            id: id.to_owned(),
            output: None,
            edits_files,
            paging,
            task,
            started: Instant::now(),
            duration: None,
            timed: false,
        };
        self.calls.insert(index, call);
        TurnEvent::ToolStarted {
            id: id.to_owned(),
            name: name.to_owned(),
            summary,
        }
    }

    /// O ambiente de cada chamada que começou desde a última leitura, pelo id dela (R15): o
    /// `@localmachine` numa tool que roda na instância. Uma chamada com um `environment` fora do
    /// turno não roda e fica de fora.
    pub fn take_placed(&mut self) -> Vec<Placed> {
        std::mem::take(&mut self.placed)
    }

    /// Se a tentativa pediu alguma tool.
    pub fn is_empty(&self) -> bool {
        self.calls.is_empty()
    }

    /// Se alguma chamada ainda roda.
    pub fn is_running(&self) -> bool {
        !self.running.is_empty()
    }

    /// Espera a próxima chamada terminar. Volta na hora quando nenhuma roda.
    pub async fn next(&mut self) -> Option<Result<(usize, ToolOutput), JoinError>> {
        self.running.join_next().await
    }

    /// Os resultados das chamadas que terminaram, na ordem dos `tool_use`, cada um seguido dos
    /// avisos dos hooks da chamada.
    pub fn results(&self) -> Vec<ContentBlock> {
        self.calls
            .values()
            .filter_map(|call| call.output.as_ref().map(|output| (call, output)))
            .flat_map(|(call, output)| {
                let result = ContentBlock::ToolResult {
                    tool_use_id: call.id.clone(),
                    content: output.content.clone(),
                    is_error: output.is_error,
                };
                std::iter::once(result)
                    .chain(output.hook_notices.iter().cloned().map(ContentBlock::Hook))
            })
            .collect()
    }

    /// Cancela as chamadas que ainda rodam e espera cada uma terminar com a saída de cancelamento:
    /// a própria, numa tool que a grava, ou [`INTERRUPTED`].
    pub async fn cancel(&mut self) {
        self.context.cancel.cancel();
        while self.is_running() {
            let finished = self.next().await;
            self.keep(finished).await;
        }
    }

    /// Espera as edições iniciadas e preserva seus resultados. As demais chamadas em execução
    /// são derrubadas e o modelo as lê como não concluídas.
    pub async fn abort(&mut self) {
        while let Some(finished) = self.running.try_join_next() {
            self.keep(Some(finished)).await;
        }
        self.context.cancel.cancel();
        for call in self.calls.values() {
            if !call.edits_files {
                call.task.abort();
            }
        }
        while self.is_running() {
            let finished = self.next().await;
            self.keep(finished).await;
        }
        for call in self.calls.values_mut() {
            if call
                .output
                .as_ref()
                .is_some_and(|output| output.is_error && output.content == INTERRUPTED)
            {
                call.output = None;
            }
        }
    }

    /// How long each call that ended since the last read ran, by its id, for the time on the card
    /// of its command (#137). A call the abort left without output is left out.
    pub fn take_durations(&mut self) -> Vec<(String, Duration)> {
        self.calls
            .values_mut()
            .filter(|call| call.output.is_some() && !call.timed)
            .filter_map(|call| {
                let duration = call.duration?;
                call.timed = true;
                Some((call.id.clone(), duration))
            })
            .collect()
    }

    /// Se o hook de alguma chamada que terminou pediu para o agente parar (`continue: false`).
    pub fn halted(&self) -> bool {
        self.calls
            .values()
            .filter_map(|call| call.output.as_ref())
            .any(|output| output.hook_halted)
    }

    /// Chamado fora do select da rodada: depois de aceitar a saída, as páginas e os anexos
    /// precisam terminar antes de processar o próximo evento de stream ou de cancelamento.
    pub async fn keep(&mut self, finished: Option<Result<(usize, ToolOutput), JoinError>>) {
        if let Some(Ok((index, mut output))) = finished
            && let Some(call) = self.calls.get_mut(&index)
        {
            call.duration = Some(call.started.elapsed());
            output = match call.paging {
                Some(false) => self.context.pages.shown(&call.id, output).await,
                Some(true) => self.context.pages.latest(&call.id, output).await,
                None => output,
            };
            // O anexo entra depois da paginação, para ficar sempre na página que o modelo recebe.
            let (content, attached) = self
                .context
                .instructions
                .attach(output.content, std::mem::take(&mut output.instructions));
            output.content = content;
            if let Some(hooks) = &self.context.hooks {
                let notices = instruction_hooks::nested(hooks, &attached, &self.context.cancel);
                output.hook_notices.extend(notices.await);
            }
            // O contexto dos hooks entra depois da redação da saída (J40): passa por ela ao entrar.
            for context in std::mem::take(&mut output.hook_context) {
                let context = self.context.redactions.text(&context);
                output.content = format!("{}\n\n{context}", output.content);
            }
            if call.edits_files
                && let Some(settings) = &self.context.settings
                && let Some(problems) = settings.edited(&output.touched).await
            {
                output.content = format!("{}\n\n{problems}", output.content);
            }
            // A base das edições externas guarda o que a chamada leu ou gravou (#128).
            if let Some(edits) = &self.context.external_edits {
                edits.record(std::mem::take(&mut output.seen)).await;
            }
            // O aviso do monitor da máquina vai no primeiro resultado que termina depois dele.
            if let Some(line) = self.context.machine.as_ref().and_then(|m| m.take_line()) {
                output.content = format!("{}\n\n{line}", output.content);
            }
            call.output = Some(output);
        }
    }
}

/// A chamada da tool, com a saída e o `error` redigidos uma vez, logo que ela termina (J40): antes
/// da paginação, dos anexos e dos hooks, para os hooks, o modelo, o banco e o stdout verem o mesmo
/// texto. Vale para toda tool do conjunto, nativa ou MCP.
pub(super) fn execution(tool: &dyn Tool, input: Value, context: ToolContext) -> ToolFuture {
    let cancel = context.cancel.clone();
    let redactions = context.redactions.clone();
    let run = tool.run(input, context);
    let run = if tool.records_cancellation() || tool.edits_files() {
        run
    } else {
        interruptible(run, cancel)
    };
    Box::pin(async move {
        let mut output = run.await;
        if let Cow::Owned(redacted) = redactions.text(&output.content) {
            output.content = redacted;
        }
        output
    })
}

impl Drop for Calls {
    fn drop(&mut self) {
        self.context.cancel.cancel();
    }
}

/// A chamada de uma tool que não grava a própria saída de cancelamento: cancelada, termina na hora
/// com [`INTERRUPTED`], mesmo presa numa leitura do disco.
fn interruptible(run: ToolFuture, cancel: CancellationToken) -> ToolFuture {
    Box::pin(async move {
        tokio::select! {
            output = run => output,
            () = cancel.cancelled() => ToolOutput::error(INTERRUPTED),
        }
    })
}

#[cfg(test)]
#[path = "calls_tests.rs"]
mod tests;
