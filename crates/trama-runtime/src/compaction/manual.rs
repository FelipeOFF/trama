//! "Compact Now" (#151): the compaction of the thread the person asks for in the composer bar,
//! between turns, as the reference's `compact_now` does on an idle thread.
//!
//! It is the compaction a round does, on demand, with the thread's preferred method and a
//! summary as a fallback. The `PreCompact` and the
//! `PostCompact` hooks fire with `trigger: "manual"`, and a `PreCompact` block stops it. The
//! marker goes on the thread's last turn, and the next turn opens from it: it fires the
//! `SessionStart` with `compact` and resends the state blocks, as the round after a compaction.
//!
//! "Soft Compaction" (#168) is the same, with soft compaction alone: no model request, and
//! nothing to compact when the thread fits its budget or no old tool result can be trimmed.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{
    Compaction, CompactionMethod, HookEvent, Message, MessageId, ModelRef, MutationVersion,
    ThreadId, Turn,
};
use trama_db::DbError;
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;

use super::soft::NOTHING_TO_TRIM;
use super::{Compacted, Job, Measured, Method, Summary, cut, flatten, view};
use crate::instance_events::InstanceEvent;
use crate::model::{self, TurnModel};
use crate::runtime::Inner;
use crate::turn_end::{ThreadHooks, thread_hooks};
use crate::usage::{self, Requested};
use crate::{Runtime, RuntimeError, Settings, agents};

/// The `trigger` of the hooks of a compaction the person asked for, as Claude Code's `/compact`.
const TRIGGER: &str = "manual";

/// Why "Compact Now" did not compact the thread, in the reference's words where it has them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum CompactNowRefusal {
    /// The thread runs on an external agent, which compacts its own context.
    #[error("This agent does not support Trama compaction.")]
    Agent,
    /// Another "Compact Now" of the thread is under way.
    #[error("This thread is already being compacted.")]
    Compacting,
    /// A turn of the thread is open: its rounds compact it when they need to.
    #[error("Wait for the turn to end before compacting.")]
    TurnRunning,
    /// The thread changed after the compaction read its messages.
    #[error("The thread changed during compaction. Try again.")]
    ThreadChanged,
    /// Nothing is left to replace: no messages, or the last marker covers them all.
    #[error("There are no messages available to compact.")]
    NothingToCompact,
    /// A `PreCompact` hook blocked it.
    #[error("A PreCompact hook blocked the compaction{}", because(.reason))]
    Blocked { reason: String },
    /// The compaction failed, as a summary request the provider refused.
    #[error("Couldn't compact the thread: {message}")]
    Failed { message: String },
}

fn because(reason: &str) -> String {
    match reason.trim() {
        "" => String::new(),
        reason => format!(": {reason}"),
    }
}

/// Which compaction the person asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Asked {
    /// "Compact Now": the method of the settings, with the summary when it does not compact.
    Now,
    /// "Soft Compaction": soft compaction alone.
    Soft,
}

impl Runtime {
    /// Compacts the thread now ("Compact Now", #151) and tells how. The thread needs to be idle,
    /// on a provider, with messages the last marker does not cover yet.
    pub async fn compact_now(&self, thread: ThreadId) -> Result<CompactionMethod, RuntimeError> {
        self.compact_idle(thread, Asked::Now).await
    }

    /// Compacts the thread now with soft compaction (#168), without a model request: the oldest
    /// tool results are trimmed to the budget of bytes (#180), and the messages stay. It is
    /// refused as "Compact Now" is, and with nothing to compact when the thread fits the budget or
    /// no old result is left to trim.
    pub async fn soft_compact(&self, thread: ThreadId) -> Result<CompactionMethod, RuntimeError> {
        self.compact_idle(thread, Asked::Soft).await
    }

    async fn compact_idle(
        &self,
        thread: ThreadId,
        asked: Asked,
    ) -> Result<CompactionMethod, RuntimeError> {
        let inner = &self.inner;
        let Some(_claim) = inner.sessions.claim_compaction(thread) else {
            return Err(CompactNowRefusal::Compacting.into());
        };
        let (root, workspace_root) = idle_place(inner, thread).await?;
        let ThreadHooks { hooks, .. } = thread_hooks(
            inner,
            thread,
            (root, workspace_root.as_deref()),
            discarded(),
        )
        .await?;
        let ready = ready(inner, thread, workspace_root.as_deref(), asked).await?;
        let chosen: Option<Box<dyn Method>> = match asked {
            Asked::Now => ready.settings.first(inner.providers.credentials()),
            Asked::Soft => Some(Box::new(ready.settings.soft_method())),
        };
        let cancel = CancellationToken::new();
        let first = chosen
            .as_ref()
            .map_or(CompactionMethod::Summary, |method| method.method());
        let instructions = match &hooks {
            Some(hooks) => pre_compact(hooks, first, &cancel).await?,
            None => None,
        };
        let job = |method| Job {
            model: &ready.model,
            turn: &ready.turn,
            messages: if method == CompactionMethod::Soft {
                &ready.soft_messages
            } else {
                &ready.messages
            },
            cancel: &cancel,
            instructions: instructions.as_deref(),
            conversation: None,
            long_context: None,
        };
        let fallback = asked == Asked::Now && ready.can_summarize;
        let (method, compacted) =
            compact_with_fallback(inner, chosen.as_deref(), fallback, job).await?;
        let marker = record(inner, thread, ready.through, ready.version, compacted).await?;
        if let Some(hooks) = &hooks {
            let mut fields = Map::new();
            let summary = marker.content.readable_summary().map(str::to_owned);
            fields.insert("compact_summary".to_owned(), summary.into());
            let outcome = hooks
                .fire(&firing(HookEvent::PostCompact, method, fields), &cancel)
                .await;
            log_notices(&outcome);
        }
        inner.events.send(InstanceEvent::ThreadChanged { thread });
        Ok(method)
    }
}

/// Compacts with the chosen method and, when it does not compact and `fallback` allows, with the
/// summary.
async fn compact_with_fallback<'a>(
    inner: &Inner,
    chosen: Option<&dyn Method>,
    fallback: bool,
    job: impl Fn(CompactionMethod) -> Job<'a>,
) -> Result<(CompactionMethod, Compacted), RuntimeError> {
    if let Some(chosen) = chosen {
        let compacted = billed(inner, chosen, job(chosen.method())).await?;
        match &compacted {
            Compacted::Failed { message, .. } if fallback => {
                tracing::info!(%message, method = chosen.method().as_str(), "the method did not compact; the summary does");
            }
            _ => return Ok((chosen.method(), compacted)),
        }
    }
    let method = Summary.method();
    Ok((method, billed(inner, &Summary, job(method)).await?))
}

/// Finds the checkout and settings root before running the hooks of an idle thread.
async fn idle_place(
    inner: &Inner,
    thread: ThreadId,
) -> Result<(PathBuf, Option<PathBuf>), RuntimeError> {
    inner
        .db
        .run(move |db| {
            let record = db.thread(thread)?;
            if db.open_turn(thread)?.is_some() {
                return Err(DbError::ThreadRunning {
                    thread: thread.to_string(),
                });
            }
            Ok((
                db.checkout(record.checkout_id)?.root,
                db.workspace_root(record.workspace_id)?,
            ))
        })
        .await
        .map_err(compaction_conflict)
}

/// What "Compact Now" compacts: the idle thread's messages through the cut, as the last markers
/// leave them, on the thread's model.
struct Ready {
    settings: super::CompactionSettings,
    model: TurnModel,
    /// The thread's last turn on the model, which the summary request is billed to.
    turn: Turn,
    messages: Vec<Message>,
    soft_messages: Vec<Message>,
    can_summarize: bool,
    through: MessageId,
    version: MutationVersion,
}

/// Reads what "Compact Now" compacts, or why there is nothing it can compact.
async fn ready(
    inner: &Inner,
    thread: ThreadId,
    workspace_root: Option<&Path>,
    asked: Asked,
) -> Result<Ready, RuntimeError> {
    let (transcript, modes, subagent) = inner
        .db
        .run(move |db| {
            Ok((
                db.load_transcript(thread)?,
                db.compaction_modes(thread)?,
                db.subagent_parent(thread)?.is_some(),
            ))
        })
        .await?;
    let version = transcript.thread.mutation_version;
    let last = transcript
        .turns
        .last()
        .map(|record| record.turn.clone())
        .ok_or(CompactNowRefusal::NothingToCompact)?;
    if !last.state.is_final() {
        return Err(CompactNowRefusal::TurnRunning.into());
    }
    let settings = inner.live_settings(workspace_root)?;
    let (selected, model) = prepare_model(inner, &settings, last.model.clone()).await?;
    let (messages, compactions) = flatten(transcript);
    let at = cut(&messages).ok_or(CompactNowRefusal::NothingToCompact)?;
    let through = messages[at].id;
    let settings = super::CompactionSettings::read(&settings)?.for_thread(modes, subagent);
    let soft = asked == Asked::Soft || settings.soft;
    let compacted = view::of(messages[..=at].to_vec(), &compactions, None);
    let can_summarize = compacted.through != Some(through);
    if !can_summarize && !soft {
        return Err(CompactNowRefusal::NothingToCompact.into());
    }
    let soft_messages = if soft {
        let api = super::NativeApi::of(&selected.provider_id, &model.model);
        view::of(messages, &compactions, api).messages
    } else {
        Vec::new()
    };
    Ok(Ready {
        settings,
        model,
        turn: Turn {
            model: selected,
            ..last
        },
        messages: compacted.messages,
        soft_messages,
        can_summarize,
        through,
        version,
    })
}

async fn prepare_model(
    inner: &Inner,
    settings: &Settings,
    last: ModelRef,
) -> Result<(ModelRef, TurnModel), RuntimeError> {
    let chosen = model::choose(&inner.providers, settings, Some(last), None).await?;
    if agents::external(settings, &chosen.spec.provider)? {
        return Err(CompactNowRefusal::Agent.into());
    }
    let prepared = model::prepare(&inner.providers, settings, &chosen.spec, chosen.listed).await?;
    let model = prepared.map_err(|failure| CompactNowRefusal::Failed {
        message: failure.message,
    })?;
    Ok((chosen.spec.model_ref(), model))
}

/// The hook firing of a compaction the person asked for, with the method that runs.
fn firing(event: HookEvent, method: CompactionMethod, mut fields: Map<String, Value>) -> Firing {
    fields.insert("trigger".to_owned(), TRIGGER.into());
    fields.insert("trama_compaction_method".to_owned(), method.as_str().into());
    Firing {
        event,
        subject: Some(TRIGGER.to_owned()),
        aliases: Vec::new(),
        fields,
    }
}

/// Fires the `PreCompact`: a block stops the compaction, and the plain text instructs the
/// summary.
async fn pre_compact(
    hooks: &crate::hooks::Hooks,
    method: CompactionMethod,
    cancel: &CancellationToken,
) -> Result<Option<String>, RuntimeError> {
    let outcome = hooks
        .fire(&firing(HookEvent::PreCompact, method, pre_fields()), cancel)
        .await;
    log_notices(&outcome);
    if let Some(refusal) = outcome.refusal {
        return Err(CompactNowRefusal::Blocked {
            reason: refusal.reason,
        }
        .into());
    }
    Ok((!outcome.compact_instructions.is_empty())
        .then(|| outcome.compact_instructions.join("\n\n")))
}

/// Records the marker of the compaction that ended well, or tells why it did not.
async fn record(
    inner: &Inner,
    thread: ThreadId,
    through: MessageId,
    version: MutationVersion,
    compacted: Compacted,
) -> Result<Compaction, RuntimeError> {
    let (content, measured) = match compacted {
        Compacted::Done {
            content, measured, ..
        } => (content, measured),
        Compacted::Failed { message, .. } if message == NOTHING_TO_TRIM => {
            return Err(CompactNowRefusal::NothingToCompact.into());
        }
        Compacted::Failed { message, .. } => {
            return Err(CompactNowRefusal::Failed { message }.into());
        }
        Compacted::Cancelled { .. } => {
            return Err(CompactNowRefusal::Failed {
                message: "the compaction stopped".to_owned(),
            }
            .into());
        }
    };
    let without_usage = measured == Measured::No;
    inner
        .db
        .run(move |db| db.record_idle_compaction(thread, through, content, without_usage, version))
        .await
        .map_err(compaction_conflict)
}

fn compaction_conflict(error: RuntimeError) -> RuntimeError {
    match error {
        RuntimeError::Db(DbError::ThreadRunning { .. }) => CompactNowRefusal::TurnRunning.into(),
        RuntimeError::Db(DbError::Conflict { .. }) => CompactNowRefusal::ThreadChanged.into(),
        error => error,
    }
}

/// The fields of the `PreCompact` besides the trigger.
fn pre_fields() -> Map<String, Value> {
    let mut fields = Map::new();
    fields.insert("custom_instructions".to_owned(), Value::Null);
    fields
}

/// A sender whose events nobody reads: between turns, there is no turn to tell.
fn discarded() -> mpsc::UnboundedSender<crate::TurnEvent> {
    mpsc::unbounded_channel().0
}

/// The notices of the hooks, which have no turn to keep them between turns.
fn log_notices(outcome: &Outcome) {
    for notice in &outcome.notices {
        tracing::info!(hook = %notice.hook, text = %notice.text, "compact now hook notice");
    }
}

/// Runs the method and records the usage of its requests, with the thread and without a round.
async fn billed(
    inner: &Inner,
    method: &dyn Method,
    job: Job<'_>,
) -> Result<Compacted, RuntimeError> {
    let requested_at = inner.clock.now();
    let turn = job.turn;
    let compacted = method.compact(job).await;
    let attempts = match &compacted {
        Compacted::Done { attempts, .. }
        | Compacted::Failed { attempts, .. }
        | Compacted::Cancelled { attempts } => attempts,
    };
    let billed = method.billed(turn);
    let requested = Requested {
        thread: Some(turn.thread_id),
        round: None,
        purpose: billed.purpose,
        access_provider: billed.access_provider,
        model_provider: billed.model_provider,
        model: billed.model,
        requested_ttl: None,
        requested_at,
    };
    usage::record(inner, requested, attempts).await?;
    Ok(compacted)
}
