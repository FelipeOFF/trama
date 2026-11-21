//! A troca de modelo da thread (H17; I43 do grill do M4b).
//!
//! O `PreModelSwitch` dispara no processo que recebe um prompt que pede outro modelo para a thread,
//! antes de gravá-lo: com o modelo da thread em `from_model`, o pedido em `to_model`, que o matcher
//! casa, e em `requested_model`, como o prompt o escreveu. Um `deny`, um `ask` ou um `defer`
//! mantêm o modelo da thread, o prompt segue com ele, e o motivo sai no stderr e fica gravado com o
//! prompt. O `PostModelSwitch` dispara quando um turno de provider abre num modelo diferente do
//! turno anterior da thread, e o contexto dele entra numa mensagem `user` que o primeiro request
//! já leva. Uma troca entre provider e agente externo não dispara nenhum dos dois (G09): os hooks
//! do turno de um agente são dele (I49).

use std::path::{Path, PathBuf};

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{ContentBlock, HookEvent, ModelRef, Role, ThreadId};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use crate::agents;
use crate::hooks::reminder;
use crate::model;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::transcript;
use crate::turn_end::{ThreadHooks, append, declares, thread_hooks};
use crate::{ModelSpec, RuntimeError, Settings, TurnEvent};

/// O `source` da troca: a pessoa pediu o modelo no prompt, como no `/model` do Claude Code.
const SOURCE: &str = "command";

/// O modelo que o prompt pede depois do `PreModelSwitch` e os avisos dos hooks, que ficam com o
/// prompt.
#[derive(Debug)]
pub struct Switch {
    /// O modelo pedido, ou nenhum quando um hook manteve o modelo da thread.
    pub requested: Option<ModelSpec>,
    /// Os avisos do `ConfigChange` que a conferência das settings disparou e os dos hooks.
    pub notices: Vec<ContentBlock>,
}

/// Dispara o `PreModelSwitch` do prompt que pede o modelo `requested` à thread que está no modelo
/// `from`, no checkout `root` do workspace em `workspace_root`. Os avisos saem em `events`. Um
/// provider que não existe é recusado antes do hook.
pub async fn requested(
    inner: &Inner,
    thread: ThreadId,
    (root, workspace_root): (PathBuf, Option<&Path>),
    from: Option<&ModelRef>,
    requested: Option<ModelSpec>,
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<Switch, RuntimeError> {
    let (Some(from), Some(to)) = (from, requested.clone()) else {
        return Ok(Switch {
            requested,
            notices: Vec::new(),
        });
    };
    let settings = inner.live_settings(workspace_root)?;
    let to = model::choose(&inner.providers, &settings, None, Some(to))
        .await?
        .spec;
    let ThreadHooks { hooks, mut notices } = if switches(&settings, from, &to)? {
        thread_hooks(inner, thread, (root, workspace_root), events).await?
    } else {
        ThreadHooks::default()
    };
    let Some(hooks) = hooks else {
        return Ok(Switch { requested, notices });
    };
    let firing = firing(HookEvent::PreModelSwitch, from, &to);
    let outcome = hooks.fire(&firing, &CancellationToken::new()).await;
    notices.extend(outcome.notices.into_iter().map(ContentBlock::Hook));
    Ok(Switch {
        requested: outcome.refusal.is_none().then_some(to),
        notices,
    })
}

/// Dispara o `PostModelSwitch` do turno de provider que abre num modelo diferente do turno anterior
/// da thread, com o contexto dos hooks numa mensagem `user` que o request seguinte leva.
pub async fn opened(context: &TurnContext) -> Result<(), RuntimeError> {
    if !declares(&context.hooks, HookEvent::PostModelSwitch) {
        return Ok(());
    }
    let Some(from) = previous_model(context).await? else {
        return Ok(());
    };
    let to = &context.turn.model;
    let spec = ModelSpec {
        effort: to.effort,
        ..ModelSpec::new(&to.provider_id, &to.model_id)
    };
    let settings = context
        .inner
        .live_settings(context.settings_root.as_deref())?;
    if !switches(&settings, &from, &spec)? {
        return Ok(());
    }
    let Some(hooks) = context.turn_hooks() else {
        return Ok(());
    };
    transcript::sync(&context.inner, context.turn.thread_id).await;
    let firing = firing(HookEvent::PostModelSwitch, &from, &spec);
    let outcome = hooks.fire(&firing, &context.cancel).await;
    let reminders: Vec<String> = outcome
        .context
        .iter()
        .map(|text| reminder(HookEvent::PostModelSwitch, text))
        .collect();
    let content: Vec<ContentBlock> = (!reminders.is_empty())
        .then(|| ContentBlock::Text {
            text: reminders.join("\n"),
        })
        .into_iter()
        .chain(outcome.notices.into_iter().map(ContentBlock::Hook))
        .collect();
    if content.is_empty() {
        return Ok(());
    }
    append(context, Role::User, content).await
}

/// O modelo do turno anterior ao do contexto, se a thread tem um.
async fn previous_model(context: &TurnContext) -> Result<Option<ModelRef>, RuntimeError> {
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let transcript = context
        .inner
        .db
        .run(move |db| db.load_transcript(thread))
        .await?;
    let records = transcript.turns;
    let Some(at) = records.iter().position(|record| record.turn.id == turn) else {
        return Ok(None);
    };
    Ok(at
        .checked_sub(1)
        .map(|previous| records[previous].turn.model.clone()))
}

/// Se ir do modelo `from` para o `to` é uma troca que dispara os hooks: o provider ou o modelo
/// mudam, e os dois lados são turnos de provider, não de um agente externo (G09).
fn switches(settings: &Settings, from: &ModelRef, to: &ModelSpec) -> Result<bool, RuntimeError> {
    if from.provider_id == to.provider && from.model_id == to.model {
        return Ok(false);
    }
    Ok(!agents::external(settings, &from.provider_id)?
        && !agents::external(settings, &to.provider)?)
}

/// O disparo do evento da troca do modelo `from` para o `to`, com o nome do destino no matcher.
fn firing(event: HookEvent, from: &ModelRef, to: &ModelSpec) -> Firing {
    let mut fields = Map::new();
    fields.insert("from_model".to_owned(), from.model_id.clone().into());
    fields.insert("to_model".to_owned(), to.model.clone().into());
    fields.insert("requested_model".to_owned(), to.to_string().into());
    fields.insert("source".to_owned(), SOURCE.into());
    Firing {
        event,
        subject: Some(to.model.clone()),
        aliases: Vec::new(),
        fields,
    }
}
