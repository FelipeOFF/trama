//! O executor das chamadas de tool de uma tentativa (H14): cada chamada roda numa task própria
//! assim que o input dela fecha, em paralelo e sem limite, e os resultados saem na ordem dos
//! `tool_use`, não na de término. Uma saída maior que uma página fica guardada em páginas, e o
//! resultado leva a primeira (H12).
//! O cancelamento do turno dá a cada chamada que roda a saída de
//! cancelamento (H22); o de uma tentativa refeita as derruba sem saída.

use std::collections::BTreeMap;
use std::sync::Arc;

use serde_json::Value;
use tokio::task::{JoinError, JoinSet};
use trama_core::ContentBlock;
use trama_llm::CancellationToken;

use super::{INTERRUPTED, ToolContext, ToolFuture, ToolOutput, ToolSet};
use crate::TurnEvent;

/// As chamadas de uma tentativa, pelo índice do bloco `tool_use` na resposta.
///
/// Descartar o executor cancela as chamadas que ainda rodam.
pub struct Calls {
    tools: Arc<ToolSet>,
    context: ToolContext,
    running: JoinSet<(usize, ToolOutput)>,
    calls: BTreeMap<usize, Call>,
}

#[derive(Debug)]
struct Call {
    id: String,
    output: Option<ToolOutput>,
}

impl Calls {
    /// O executor das tools de `tools`, que rodam no contexto do turno.
    pub fn new(tools: Arc<ToolSet>, context: ToolContext) -> Self {
        Self {
            tools,
            context,
            running: JoinSet::new(),
            calls: BTreeMap::new(),
        }
    }

    /// Começa a chamada do bloco `index`, com o input completo, e devolve o evento que a anuncia.
    pub fn start(&mut self, index: usize, id: &str, name: &str, input: Value) -> TurnEvent {
        let (summary, run, paging): (String, ToolFuture, Option<bool>) =
            if let Some(tool) = self.tools.get(name) {
                let summary = tool.summary(&input);
                let run = tool.run(input, self.context.clone());
                let run = if tool.records_cancellation() {
                    run
                } else {
                    interruptible(run, self.context.cancel.clone())
                };
                let paging = tool.pages_long_output().then(|| tool.latest_page_first());
                (summary, run, paging)
            } else {
                let missing = ToolOutput::error(format!("There is no tool named `{name}`."));
                (String::new(), Box::pin(async move { missing }), None)
            };
        let (pages, call) = (self.context.pages.clone(), id.to_owned());
        self.running.spawn(async move {
            let output = run.await;
            let output = match paging {
                Some(false) => pages.shown(&call, output).await,
                Some(true) => pages.latest(&call, output).await,
                None => output,
            };
            (index, output)
        });
        let call = Call {
            id: id.to_owned(),
            output: None,
        };
        self.calls.insert(index, call);
        TurnEvent::ToolStarted {
            id: id.to_owned(),
            name: name.to_owned(),
            summary,
        }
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
    pub async fn finish_next(&mut self) {
        if let Some(finished) = self.running.join_next().await {
            self.keep(finished);
        }
    }

    /// Os resultados das chamadas que terminaram, na ordem dos `tool_use`.
    pub fn results(&self) -> Vec<ContentBlock> {
        self.calls
            .values()
            .filter_map(|call| {
                let output = call.output.as_ref()?;
                Some(ContentBlock::ToolResult {
                    tool_use_id: call.id.clone(),
                    content: output.content.clone(),
                    is_error: output.is_error,
                })
            })
            .collect()
    }

    /// Cancela as chamadas que ainda rodam e espera cada uma terminar com a saída de cancelamento:
    /// a própria, numa tool que a grava, ou [`INTERRUPTED`].
    pub async fn cancel(&mut self) {
        self.context.cancel.cancel();
        while self.is_running() {
            self.finish_next().await;
        }
    }

    /// Derruba as chamadas que ainda rodam: a task delas cai sem saída, e o modelo as lê como não
    /// concluídas. As que já terminaram ficam com o resultado.
    pub fn abort(&mut self) {
        while let Some(finished) = self.running.try_join_next() {
            self.keep(finished);
        }
        self.running.abort_all();
    }

    fn keep(&mut self, finished: Result<(usize, ToolOutput), JoinError>) {
        if let Ok((index, output)) = finished
            && let Some(call) = self.calls.get_mut(&index)
        {
            call.output = Some(output);
        }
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
