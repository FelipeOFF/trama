//! Uma chamada de tool com os hooks dela (I04, I17, I18, I53 do grill do M4b).
//!
//! Tudo roda na task da chamada: o `PreToolUse` antes da tool, que pode negá-la ou reescrever o
//! input, e depois dela o `PostToolUse`, no sucesso, ou o `PostToolUseFailure`, na falha e na
//! interrupção. A rodada não espera os hooks de uma chamada para seguir com as outras.
//!
//! O hook vê a tool com o nome e os campos do Claude Code, e o `updatedInput` volta pelos mesmos
//! campos. O que o modelo lê de um hook, o motivo de uma recusa ou um contexto, vai no resultado
//! da chamada; o contexto entra depois da paginação, para ficar sempre na página que o modelo
//! recebe.

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};
use trama_core::HookEvent;
use trama_extensions::tool_names;
use trama_hooks::{Decision, Firing, Outcome};
use trama_llm::CancellationToken;

use super::{INTERRUPTED, Tool, ToolContext, ToolFuture, ToolOutput};
use crate::environments::PARAMETER;
use crate::hooks::{Hooks, reminder};

/// Quanto os hooks de uma chamada interrompida têm para rodar depois do cancelamento, como no
/// Claude Code.
const AFTER_INTERRUPT: Duration = Duration::from_secs(10);

/// A chamada que os hooks veem: o nome da tool, o id e, numa tool que roda num ambiente remoto,
/// o nome dele.
pub struct Called {
    pub name: String,
    pub id: String,
    /// O ambiente remoto da chamada, que o hook recebe em `trama_environment` (J05); `None` numa
    /// chamada no `@localmachine`. O hook roda sempre na instância, com o cwd no checkout local.
    pub environment: Option<String>,
}

/// A chamada de `tool` com os hooks do turno em volta.
pub fn call(
    hooks: Hooks,
    tool: Arc<dyn Tool>,
    called: Called,
    input: Value,
    context: ToolContext,
) -> ToolFuture {
    Box::pin(async move {
        let call = Call {
            hooks: &hooks,
            name: &called.name,
            id: &called.id,
            environment: called.environment.as_deref(),
        };
        call.run(tool, input, context).await
    })
}

struct Call<'a> {
    hooks: &'a Hooks,
    name: &'a str,
    id: &'a str,
    environment: Option<&'a str>,
}

impl Call<'_> {
    async fn run(&self, tool: Arc<dyn Tool>, input: Value, context: ToolContext) -> ToolOutput {
        let cancel = context.cancel.clone();
        let root = self.hooks.root().to_path_buf();
        let before = self
            .hooks
            .fire(
                &self.firing(HookEvent::PreToolUse, &input, Map::new()),
                &cancel,
            )
            .await;
        if before.interrupted || cancel.is_cancelled() {
            return hooked(ToolOutput::error(INTERRUPTED), before, None);
        }
        if let Some(refusal) = &before.refusal {
            let output = ToolOutput::error(refused(refusal.decision, &refusal.reason));
            return hooked(output, before, None);
        }
        let input = match &before.updated_input {
            Some(updated) => placed(
                tool_names::tool_input(self.name, &input, updated.clone(), &root),
                &input,
            ),
            None => input,
        };
        let redactions = context.redactions.clone();
        let started = Instant::now();
        let mut output = super::calls::execution(tool.as_ref(), input.clone(), context).await;
        let fields = |outcome: &str, value: Value| {
            let mut fields = Map::new();
            fields.insert(outcome.to_owned(), value);
            let millis = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
            fields.insert("duration_ms".to_owned(), millis.into());
            fields
        };
        let (event, after) = if output.is_error {
            let mut fields = fields("error", output.content.clone().into());
            fields.insert("is_interrupt".to_owned(), cancel.is_cancelled().into());
            let firing = self.firing(HookEvent::PostToolUseFailure, &input, fields);
            (firing.event, self.after_failure(&firing, &cancel).await)
        } else {
            let fields = fields("tool_response", output.content.clone().into());
            let firing = self.firing(HookEvent::PostToolUse, &input, fields);
            (firing.event, self.hooks.fire(&firing, &cancel).await)
        };
        // O texto do hook entra depois da redação da saída (J40): passa por ela ao entrar.
        if let Some(updated) = &after.updated_output {
            output.content = redactions.text(updated).into_owned();
        }
        hooked(output, before, Some((event, after)))
    }

    /// O `PostToolUseFailure`: numa chamada que o cancelamento interrompeu, os hooks têm
    /// [`AFTER_INTERRUPT`] para rodar.
    async fn after_failure(&self, firing: &Firing, cancel: &CancellationToken) -> Outcome {
        if !cancel.is_cancelled() {
            return self.hooks.fire(firing, cancel).await;
        }
        // Descartar o disparo no fim do prazo mata os hooks que ainda rodam.
        let uncancelled = CancellationToken::new();
        tokio::time::timeout(AFTER_INTERRUPT, self.hooks.fire(firing, &uncancelled))
            .await
            .unwrap_or_default()
    }

    /// O disparo de um evento de tool, com o nome e o input da tool como o hook os vê.
    fn firing(&self, event: HookEvent, input: &Value, extra: Map<String, Value>) -> Firing {
        let subject = tool_names::hook_name(self.name, input).into_owned();
        let mut fields = Map::new();
        fields.insert("tool_name".to_owned(), subject.clone().into());
        fields.insert(
            "tool_input".to_owned(),
            tool_names::hook_input(self.name, input, self.hooks.root()),
        );
        fields.insert("tool_use_id".to_owned(), self.id.into());
        if let Some(environment) = self.environment {
            fields.insert("trama_environment".to_owned(), environment.into());
        }
        fields.extend(extra);
        Firing {
            event,
            aliases: self.hooks.aliases(&subject),
            subject: Some(subject),
            fields,
        }
    }
}

/// A saída com o que os hooks mudaram: os contextos, que entram depois da paginação, e os avisos.
fn hooked(
    mut output: ToolOutput,
    before: Outcome,
    after: Option<(HookEvent, Outcome)>,
) -> ToolOutput {
    for (event, outcome) in std::iter::once((HookEvent::PreToolUse, before)).chain(after) {
        output
            .hook_context
            .extend(outcome.context.iter().map(|text| reminder(event, text)));
        output.hook_notices.extend(outcome.notices);
        output.hook_halted |= outcome.halt.is_some();
    }
    output
}

/// O que o modelo lê de uma chamada que um `PreToolUse` recusou. O Trama não pede confirmação, então
/// `ask` e `defer` também negam (I18).
fn refused(decision: Decision, reason: &str) -> String {
    let refusal = match decision {
        Decision::Deny => "A PreToolUse hook denied this tool call, so it did not run.",
        Decision::Ask | Decision::Defer => {
            "A PreToolUse hook asked to confirm this tool call with the user, but Trama does not \
             ask for confirmation, so the call was denied and did not run."
        }
    };
    if reason.is_empty() {
        refusal.to_owned()
    } else {
        format!("{refusal}\nReason: {reason}")
    }
}

/// O input que o `updatedInput` de um hook deu, no ambiente em que a chamada foi decidida antes
/// do hook: o transcript, os hooks e o `trama_environment` gravam esse ambiente, e o hook não o
/// troca nem o apaga, como faz o `Write` que volta como o `edit_file` que cria o arquivo.
fn placed(updated: Value, original: &Value) -> Value {
    let Value::Object(mut fields) = updated else {
        return updated;
    };
    fields.remove(PARAMETER);
    if let Some(environment) = original.get(PARAMETER) {
        fields.insert(PARAMETER.to_owned(), environment.clone());
    }
    Value::Object(fields)
}
