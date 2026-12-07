//! A sessão dos hooks (I08 e I40 do grill do M4b): a thread é a sessão, e o `session_id` é o id
//! dela.
//!
//! O `SessionStart` dispara quando o processo começa a executar a thread num turno de provider,
//! uma vez por thread em cada processo: `startup` no primeiro turno da thread e `resume` nos
//! outros. Ele dispara também depois de cada compactação da thread, com `compact`. O contexto dos
//! hooks entra numa mensagem `user` do turno, que o request seguinte já leva: no começo do turno,
//! antes do prompt, como no Claude Code, ou logo depois do marcador da compactação. A compactação nativa chega dentro de uma resposta,
//! e o `SessionStart` dela espera o começo da rodada seguinte da thread no processo, para o
//! contexto não ficar no meio da resposta. Numa thread de agente externo, os hooks são do agente
//! (I49).
//!
//! Numa filha nativa (#188, L110), cada turno novo dispara o `SubagentStart` (L117), com o id
//! do perfil como matcher, e o contexto novo entra antes do prompt do turno. A filha é uma sessão
//! própria e dispara também o `SessionStart` (L116), cujo contexto vem antes do dela.
//!
//! O `SessionEnd` dispara no fechamento do runtime ([`Runtime::close`]), com o `reason` `other`,
//! para cada thread em que o processo disparou o `SessionStart`, com o orçamento curto do Claude
//! Code.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use serde_json::Map;
use tokio::sync::mpsc;
use trama_core::{ContentBlock, HookEvent, HookNotice, Message, Role, ThreadId};
use trama_hooks::Firing;
use trama_llm::CancellationToken;

use crate::hooks::{drop_repeated_subagent_starts, reminder};
use crate::instruction_hooks;
use crate::round::TurnContext;
use crate::runtime::Inner;
use crate::transcript;
use crate::turn_end::{ThreadHooks, declares, thread_hooks};
use crate::{Runtime, RuntimeError};

/// O `reason` do `SessionEnd` no fechamento do runtime: o do Claude Code fora da saída pelo prompt
/// interativo.
const END_REASON: &str = "other";

/// As threads que este processo começou a executar, com o lugar de cada uma, as que esperam o
/// `SessionStart` de uma compactação nativa e os arquivos de instruções que cada uma leu.
#[derive(Debug, Default)]
pub struct Sessions {
    started: Mutex<HashMap<ThreadId, Place>>,
    compacted: Mutex<HashSet<ThreadId>>,
    /// The threads "Compact Now" is compacting.
    compacting: Mutex<HashSet<ThreadId>>,
    instructions: Mutex<HashMap<ThreadId, instruction_hooks::Seen>>,
}

/// The claim of "Compact Now" on a thread, given back when dropped.
pub struct CompactionClaim<'a> {
    sessions: &'a Sessions,
    thread: ThreadId,
}

impl Drop for CompactionClaim<'_> {
    fn drop(&mut self) {
        self.sessions
            .compacting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.thread);
    }
}

/// Onde a thread começou: o checkout dela e a raiz do workspace de onde vêm as settings.
#[derive(Debug, Clone)]
struct Place {
    root: PathBuf,
    settings_root: Option<PathBuf>,
}

impl Sessions {
    /// Marca a thread como começada e diz se ela ainda não tinha começado no processo.
    fn begin(&self, thread: ThreadId, place: Place) -> bool {
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        if started.contains_key(&thread) {
            return false;
        }
        started.insert(thread, place);
        true
    }

    /// Esquece as threads apagadas, sem o `SessionEnd`.
    pub fn forget(&self, threads: &[ThreadId]) {
        self.started
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|thread, _| !threads.contains(thread));
        self.compacted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|thread| !threads.contains(thread));
        self.instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .retain(|thread, _| !threads.contains(thread));
    }

    /// Esquece as threads começadas, com os arquivos de instruções que elas leram, e devolve cada
    /// uma com o lugar dela.
    fn end(&self) -> Vec<(ThreadId, Place)> {
        self.instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        std::mem::take(&mut *self.started.lock().unwrap_or_else(PoisonError::into_inner))
            .into_iter()
            .collect()
    }

    /// Os arquivos de instruções do turno que entraram ou mudaram desde o último turno da thread
    /// no processo; todos no primeiro.
    pub fn fresh_instructions(
        &self,
        thread: ThreadId,
        files: Vec<instruction_hooks::Loaded>,
    ) -> Vec<instruction_hooks::Loaded> {
        self.instructions
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(thread)
            .or_default()
            .fresh(files)
    }

    /// Marca que a thread teve uma compactação nativa, cujo `SessionStart` vem na rodada seguinte.
    pub fn mark_compacted(&self, thread: ThreadId) {
        self.compacted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread);
    }

    /// Claims the thread for "Compact Now"; `None` while it is being compacted already.
    pub fn claim_compaction(&self, thread: ThreadId) -> Option<CompactionClaim<'_>> {
        let inserted = self
            .compacting
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread);
        inserted.then(|| CompactionClaim {
            sessions: self,
            thread,
        })
    }

    /// Tira a marca da compactação nativa da thread e diz se ela estava lá.
    fn take_compacted(&self, thread: ThreadId) -> bool {
        self.compacted
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&thread)
    }
}

/// Dispara, no começo da rodada, o `SessionStart` que a thread espera: na primeira rodada dela no
/// processo, com `startup` no primeiro turno dela e `resume` nos outros, e depois de uma
/// compactação nativa, com `compact`. O hook do começo da thread vê o transcript com o prompt do
/// turno, e o contexto dele entra antes do prompt.
pub async fn start(
    context: &TurnContext,
    opening: bool,
    manually_compacted: bool,
) -> Result<(), RuntimeError> {
    let thread = context.turn.thread_id;
    let place = Place {
        root: context.root.clone(),
        settings_root: context.settings_root.clone(),
    };
    let starts_session = context.inner.sessions.begin(thread, place);
    let profile = context
        .subagents
        .profile()
        .filter(|_| opening && declares(&context.hooks, HookEvent::SubagentStart));
    if profile.is_some() || (starts_session && declares(&context.hooks, HookEvent::SessionStart)) {
        transcript::sync(&context.inner, thread).await;
    }
    let startup = if starts_session {
        let source = if context.turn.index == 0 {
            "startup"
        } else {
            "resume"
        };
        collect(context, &session_start(source, &context.turn)).await?
    } else {
        Vec::new()
    };
    if let Some(profile) = profile
        && !context.cancel.is_cancelled()
    {
        subagent_start(context, profile).await?;
    }
    // SessionStart fires first and is prepended last to preserve the same order in the prompt.
    record(context, startup, Spot::Start).await?;
    if context.inner.sessions.take_compacted(thread) || manually_compacted {
        fire(context, "compact", Spot::End).await?;
    }
    Ok(())
}

/// Dispara o `SessionStart` com `compact` logo depois de uma compactação da thread e devolve a
/// mensagem com o contexto dos hooks, que entra depois do marcador.
pub async fn after_compaction(context: &TurnContext) -> Result<Option<Message>, RuntimeError> {
    fire(context, "compact", Spot::End).await
}

/// Onde a mensagem com o contexto dos hooks entra no turno.
#[derive(Debug, Clone, Copy)]
enum Spot {
    /// No começo, antes do prompt.
    Start,
    /// No fim, depois do que o turno já tem.
    End,
}

async fn fire(
    context: &TurnContext,
    source: &str,
    spot: Spot,
) -> Result<Option<Message>, RuntimeError> {
    let content = collect(context, &session_start(source, &context.turn)).await?;
    record(context, content, spot).await
}

fn session_start(source: &str, turn: &trama_core::Turn) -> Firing {
    let mut fields = Map::new();
    fields.insert("source".to_owned(), source.into());
    fields.insert("model".to_owned(), turn.model.model_id.clone().into());
    Firing {
        event: HookEvent::SessionStart,
        subject: Some(source.to_owned()),
        aliases: Vec::new(),
        fields,
    }
}

/// Fires the `SubagentStart` of a native child (#188, L110), with the profile id as the
/// `agent_type` the matcher matches and the child's id as the `agent_id`; the hooks' context goes
/// before the prompt.
async fn subagent_start(context: &TurnContext, profile: &str) -> Result<(), RuntimeError> {
    let firing = Firing {
        event: HookEvent::SubagentStart,
        subject: Some(profile.to_owned()),
        aliases: Vec::new(),
        fields: crate::subagents::agent_fields(context.turn.thread_id, profile),
    };
    let content = collect(context, &firing).await?;
    record(context, content, Spot::Start).await?;
    Ok(())
}

/// Fires the event, if the thread declares it, and collects the hooks' context and notices.
async fn collect(
    context: &TurnContext,
    firing: &Firing,
) -> Result<Vec<ContentBlock>, RuntimeError> {
    let event = firing.event;
    if !declares(&context.hooks, event) {
        return Ok(Vec::new());
    }
    let Some(hooks) = context.turn_hooks() else {
        return Ok(Vec::new());
    };
    let mut outcome = hooks.fire(firing, &context.cancel).await;
    if event == HookEvent::SubagentStart {
        drop_repeated_subagent_starts(context, &mut outcome.context, |text| Some(text.as_str()))
            .await?;
    }
    let reminders: Vec<_> = outcome
        .context
        .iter()
        .map(|text| reminder(event, text))
        .collect();
    Ok((!reminders.is_empty())
        .then(|| ContentBlock::Text {
            text: reminders.join("\n"),
        })
        .into_iter()
        .chain(outcome.notices.into_iter().map(ContentBlock::Hook))
        .collect())
}

async fn record(
    context: &TurnContext,
    content: Vec<ContentBlock>,
    spot: Spot,
) -> Result<Option<Message>, RuntimeError> {
    if content.is_empty() {
        return Ok(None);
    }
    let (thread, turn) = (context.turn.thread_id, context.turn.id);
    let message = context
        .inner
        .db
        .write(thread, move |db, version| match spot {
            Spot::Start => db.prepend_message(turn, Role::User, content.clone(), version),
            Spot::End => db.append_message(turn, Role::User, content.clone(), version),
        })
        .await?;
    Ok(Some(message))
}

impl Runtime {
    /// Fecha o runtime (I08): dispara o `SessionEnd` de cada thread que ele começou a executar,
    /// com o `reason` `other` e o orçamento curto do Claude Code, e devolve os avisos dos hooks.
    /// Cada thread fecha uma vez: o runtime esquece as threads que fechou, e uma que ele executar
    /// depois começa outra sessão.
    pub async fn close(&self) -> Vec<HookNotice> {
        let mut notices = Vec::new();
        for (thread, place) in self.inner.sessions.end() {
            match end(&self.inner, thread, place).await {
                Ok(more) => notices.extend(more),
                Err(error) => tracing::warn!(%error, %thread, "the SessionEnd hooks did not run"),
            }
        }
        // Wait for writes already queued by the UI, even when there were no session hooks.
        if let Err(error) = self.inner.db.run(|_| Ok(())).await {
            tracing::warn!(%error, "pending database writes could not be flushed");
        }
        notices
    }
}

/// Dispara o `SessionEnd` da thread com os hooks que as settings dela têm agora, depois do
/// `ConfigChange` de uma mudança que ela ainda não aceitou, e devolve os avisos dos dois.
async fn end(
    inner: &Inner,
    thread: ThreadId,
    place: Place,
) -> Result<Vec<HookNotice>, RuntimeError> {
    let workspace = (place.root, place.settings_root.as_deref());
    let silent = mpsc::unbounded_channel().0;
    let ThreadHooks { hooks, notices } = thread_hooks(inner, thread, workspace, silent).await?;
    let mut shown: Vec<HookNotice> = notices
        .into_iter()
        .filter_map(|block| match block {
            ContentBlock::Hook(notice) => Some(notice),
            _ => None,
        })
        .collect();
    let Some(hooks) = hooks else {
        return Ok(shown);
    };
    let mut fields = Map::new();
    fields.insert("reason".to_owned(), END_REASON.into());
    let firing = Firing {
        event: HookEvent::SessionEnd,
        subject: Some(END_REASON.to_owned()),
        aliases: Vec::new(),
        fields,
    };
    shown.extend(hooks.fire(&firing, &CancellationToken::new()).await.notices);
    Ok(shown)
}
