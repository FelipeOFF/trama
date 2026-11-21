//! O `UserPromptSubmit` (I17, I24 do grill do M4b): o hook roda no processo que recebe o prompt,
//! antes de ele ser gravado ou entrar na fila, na thread nova, na ociosa, na fila e no enviar
//! agora. Um bloqueio, ou um `continue: false`, recusa o envio com o motivo, e nada é gravado. O
//! contexto do hook, e o texto puro de um exit 0, entram no prompt como lembretes, com os avisos
//! dos hooks, e ficam gravados com ele: a mensagem que sai da fila já os leva, e não dispara o hook
//! de novo. Antes dele, uma mudança nas settings que a thread ainda não aceitou passa pelo
//! `ConfigChange` (I70), e os avisos dela também ficam com o prompt. Numa thread de agente
//! externo, o hook é do agente (I49).

use std::path::{Path, PathBuf};

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{ContentBlock, HookEvent, ThreadId};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use crate::hook_model::HookModel;
use crate::hooks::reminder;
use crate::references::Attached;
use crate::runtime::Inner;
use crate::turn_end::{ThreadHooks, text, thread_hooks};
use crate::{RuntimeError, TurnEvent};

/// Dispara o `UserPromptSubmit` com o prompt da thread, como a pessoa o escreveu, sem os resources
/// anexados (I24), no checkout `root` do workspace em `workspace_root`, e devolve o prompt com o
/// que os hooks acrescentaram. Os avisos saem em `events`, e o `model` responde aos hooks
/// `prompt`.
pub async fn submit(
    inner: &Inner,
    thread: ThreadId,
    (root, workspace_root): (PathBuf, Option<&Path>),
    prompt: Attached,
    events: mpsc::UnboundedSender<TurnEvent>,
    model: &HookModel,
) -> Result<Vec<ContentBlock>, RuntimeError> {
    let ThreadHooks { hooks, notices } =
        thread_hooks(inner, thread, (root, workspace_root), events).await?;
    let typed = text(prompt.written());
    let mut content = prompt.content;
    content.extend(notices);
    let Some(hooks) = hooks.map(|hooks| hooks.with_model(model)) else {
        return Ok(content);
    };
    let mut fields = Map::new();
    fields.insert("prompt".to_owned(), typed.into());
    let firing = Firing {
        event: HookEvent::UserPromptSubmit,
        subject: None,
        aliases: Vec::new(),
        fields,
    };
    let outcome = hooks.fire(&firing, &CancellationToken::new()).await;
    if let Some(reason) = outcome
        .refusal
        .map(|refusal| refusal.reason)
        .or(outcome.halt)
    {
        return Err(RuntimeError::PromptBlocked { reason });
    }
    if !outcome.context.is_empty() {
        let text = outcome
            .context
            .iter()
            .map(|context| reminder(HookEvent::UserPromptSubmit, context))
            .collect::<Vec<_>>()
            .join("\n");
        content.push(ContentBlock::Text { text });
    }
    content.extend(outcome.notices.into_iter().map(ContentBlock::Hook));
    Ok(content)
}
