//! Os hooks do fim do turno de provider (F09, F10, I17, I53 do grill do M4b).
//!
//! O `StopFailure` dispara depois que o turno fecha `failed`, ou `completed` com `max_tokens`,
//! no processo que o fecha: o que executou o turno, já sem a reserva, ou o que encerrou o turno
//! de reserva vencida de um processo que parou. Ele só observa: o que o hook responde não muda
//! nada, e os avisos dele saem em [`TurnEvent::Hook`], porque o turno já fechou. Um turno
//! cancelado não dispara nada, e o turno de um agente externo fica com os hooks do agente.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{
    ContentBlock, HookEvent, Role, StopFailureError, ThreadId, Turn, TurnEndHook, TurnId, TurnState,
};
use trama_db::DbError;
use trama_extensions::HookCatalog;
use trama_hooks::{Firing, Handler};
use trama_llm::CancellationToken;

use crate::agents;
use crate::config_change::{self, Check};
use crate::hook_mcp::HookMcp;
use crate::hooks::{self, Hooks};
use crate::mcp;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::{RuntimeError, Settings, TurnEvent};

/// O começo do texto de uma falha do provider, antes do status e da mensagem dele.
const API_ERROR: &str = "API Error: ";

/// Os hooks da thread fora de uma rodada e o que a conferência das settings deixou para o
/// transcript.
#[derive(Default)]
pub struct ThreadHooks {
    /// Os hooks; `None` sem nenhum.
    pub hooks: Option<Hooks>,
    /// Os avisos do `ConfigChange` e das mudanças nos hooks e no MCP, que quem carrega os hooks
    /// grava com o que ele grava, como o prompt.
    pub notices: Vec<ContentBlock>,
}

/// Os hooks da thread fora de uma rodada, das settings do workspace em `workspace_root` depois de
/// conferi-las (I70): uma mudança que a thread ainda não aceitou passa antes pelo `ConfigChange`,
/// e os hooks saem da versão que resultar. Entram os das skills já invocadas na thread, nenhuma
/// numa thread que ainda vai nascer, com o checkout em `root`. Os avisos saem em `events`.
pub async fn thread_hooks(
    inner: &Inner,
    thread: ThreadId,
    (root, workspace_root): (PathBuf, Option<&Path>),
    events: mpsc::UnboundedSender<TurnEvent>,
) -> Result<ThreadHooks, RuntimeError> {
    let settings = inner.live_settings(workspace_root)?;
    let warned = hooks::Warned::default();
    let cancel = CancellationToken::new();
    let parent = inner
        .db
        .run(move |db| Ok(db.native_child(thread)?.map(|child| child.parent)))
        .await?;
    let check = Check {
        inner,
        thread,
        parent,
        root: &root,
        events: &events,
        cancel: &cancel,
        warned: &warned,
        mcp: None,
    };
    let (settings, recorded) = config_change::check(&check, settings).await?;
    let skills = inner
        .db
        .run(move |db| match db.skill_invocations(thread) {
            Err(DbError::NotFound { .. }) => Ok(Vec::new()),
            skills => skills,
        })
        .await?;
    let mut list = hooks::list(&settings, inner.home.as_deref(), Some(&root));
    hooks::add_skills(&mut list, &skills, &root);
    for problem in list.problems {
        tracing::debug!(%problem, "hook left out outside the turn");
    }
    let mcp = hook_mcp(inner, thread, &root, &list.catalog, &settings).await;
    let hooks = Hooks::new(inner, Arc::new(list.catalog), thread, root, events, warned)
        .map(|hooks| hooks.in_child_of(parent));
    Ok(ThreadHooks {
        hooks: match (hooks, mcp) {
            (Some(hooks), Some(mcp)) => Some(hooks.with_mcp(mcp)),
            (hooks, _) => hooks,
        },
        notices: recorded.into_iter().flatten().collect(),
    })
}

/// O MCP da thread para os hooks `mcp_tool` do catálogo, das `settings`; `None` sem nenhum.
pub async fn hook_mcp(
    inner: &Inner,
    thread: ThreadId,
    root: &Path,
    catalog: &HookCatalog,
    settings: &Settings,
) -> Option<HookMcp> {
    let calls_mcp = catalog
        .sourced()
        .iter()
        .any(|sourced| matches!(sourced.hook.handler, Handler::McpTool(_)));
    if !calls_mcp {
        return None;
    }
    Some(mcp::hook_mcp(inner, thread, root, settings).await)
}

/// Dispara o `StopFailure` do turno que este processo fechou, se o estado final pede (F10), com
/// os hooks que as settings da thread têm agora.
pub async fn closed(
    inner: &Inner,
    turn: &Turn,
    events: mpsc::UnboundedSender<TurnEvent>,
    cancel: &CancellationToken,
) {
    if let Err(error) = fire_stop_failure(inner, turn, events, cancel).await {
        tracing::warn!(%error, "the StopFailure hooks did not run");
    }
}

/// Dispara o `StopFailure` do turno de reserva vencida que este processo encerrou, salvo num
/// turno de agente externo, cujos hooks são do agente (G09, I49).
pub async fn expired(inner: &Inner, turn: &Turn, events: mpsc::UnboundedSender<TurnEvent>) {
    match external(inner, turn).await {
        Ok(false) => closed(inner, turn, events, &CancellationToken::new()).await,
        Ok(true) => {}
        Err(error) => tracing::warn!(%error, "the StopFailure hooks did not run"),
    }
}

/// Se o turno é de um agente externo, pelas settings que a thread tem agora.
async fn external(inner: &Inner, turn: &Turn) -> Result<bool, RuntimeError> {
    let (_, workspace_root) = workspace_root(inner, turn.thread_id).await?;
    let settings = inner.live_settings(workspace_root.as_deref())?;
    Ok(agents::external(&settings, &turn.model.provider_id)?)
}

async fn fire_stop_failure(
    inner: &Inner,
    turn: &Turn,
    events: mpsc::UnboundedSender<TurnEvent>,
    cancel: &CancellationToken,
) -> Result<(), RuntimeError> {
    let Some(TurnEndHook::StopFailure(error)) = TurnEndHook::for_state(&turn.state) else {
        return Ok(());
    };
    let (root, workspace_root) = workspace_root(inner, turn.thread_id).await?;
    let place = (root, workspace_root.as_deref());
    let Some(hooks) = thread_hooks(inner, turn.thread_id, place, events)
        .await?
        .hooks
    else {
        return Ok(());
    };
    let (details, last) = match &turn.state {
        TurnState::Failed { message, .. } => (
            Some(
                message
                    .strip_prefix(API_ERROR)
                    .unwrap_or(message)
                    .to_owned(),
            ),
            message.clone(),
        ),
        _ => (None, last_reply(inner, turn.thread_id, turn.id).await?),
    };
    // A mensagem do provider pode citar o que o request levou: o hook a recebe redigida.
    let redactions = inner.redactions();
    let details = details.map(|details| redactions.text(&details).into_owned());
    let last = redactions.text(&last).into_owned();
    hooks
        .fire(&stop_failure(error, details, last), cancel)
        .await;
    Ok(())
}

/// O disparo do `StopFailure`, com o tipo de erro no matcher.
fn stop_failure(error: StopFailureError, details: Option<String>, last: String) -> Firing {
    let mut fields = Map::new();
    fields.insert("error".to_owned(), error.as_str().into());
    if let Some(details) = details {
        fields.insert("error_details".to_owned(), details.into());
    }
    fields.insert("last_assistant_message".to_owned(), last.into());
    Firing {
        event: HookEvent::StopFailure,
        subject: Some(error.as_str().to_owned()),
        aliases: Vec::new(),
        fields,
    }
}

/// O checkout da thread e a raiz do workspace de onde vêm as settings dela.
async fn workspace_root(
    inner: &Inner,
    thread: ThreadId,
) -> Result<(PathBuf, Option<PathBuf>), RuntimeError> {
    inner
        .db
        .run(move |db| {
            let workspace = db.thread(thread)?.workspace_id;
            Ok((db.thread_scope(thread)?.root, db.workspace_root(workspace)?))
        })
        .await
}

/// O texto da última resposta do assistente no turno.
pub async fn last_reply(
    inner: &Inner,
    thread: ThreadId,
    id: TurnId,
) -> Result<String, RuntimeError> {
    let transcript = inner.db.run(move |db| db.load_transcript(thread)).await?;
    let reply = transcript
        .turns
        .iter()
        .filter(|record| record.turn.id == id)
        .flat_map(|record| &record.messages)
        .rfind(|message| message.role == Role::Assistant);
    Ok(reply.map_or_else(String::new, |message| text(&message.content)))
}

/// O texto dos blocos de texto, um depois do outro.
pub fn text(content: &[ContentBlock]) -> String {
    content
        .iter()
        .filter_map(|block| match block {
            ContentBlock::Text { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Se algum hook do catálogo é do evento.
pub fn declares(catalog: &HookCatalog, event: HookEvent) -> bool {
    catalog.hooks().any(|hook| hook.event == event)
}

/// Grava uma mensagem no fim do turno aberto.
pub async fn append(
    context: &TurnContext,
    role: Role,
    content: Vec<ContentBlock>,
) -> Result<(), RuntimeError> {
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    context
        .inner
        .db
        .write(thread, move |db, version| {
            db.append_message(turn, role, content.clone(), version)
        })
        .await?;
    Ok(())
}
