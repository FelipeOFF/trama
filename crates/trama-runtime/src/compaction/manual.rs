//! "Compact Now" (#151): the compaction of the thread the person asks for in the composer bar,
//! between turns, as the reference's `compact_now` does on an idle thread.
//!
//! It is the compaction a round does, on demand: Jev when the settings pick it, the summary
//! otherwise and when Jev does not compact, on the thread's model. The `PreCompact` and the
//! `PostCompact` hooks fire with `trigger: "manual"`, and a `PreCompact` block stops it. The
//! marker goes on the thread's last turn, and the next turn opens from it: it fires the
//! `SessionStart` with `compact` and resends the state blocks, as the round after a compaction.

use std::path::PathBuf;

use serde_json::{Map, Value};
use tokio::sync::mpsc;
use trama_core::{Compaction, CompactionMethod, HookEvent, Message, MessageId, ThreadId, Turn};
use trama_db::DbError;
use trama_hooks::{Firing, Outcome};
use trama_llm::CancellationToken;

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

impl Runtime {
    /// Compacts the thread now ("Compact Now", #151) and tells how. The thread needs to be idle,
    /// on a provider, with messages the last marker does not cover yet.
    pub async fn compact_now(&self, thread: ThreadId) -> Result<CompactionMethod, RuntimeError> {
        let inner = &self.inner;
        let Some(_claim) = inner.sessions.claim_compaction(thread) else {
            return Err(CompactNowRefusal::Compacting.into());
        };
        let ready = ready(inner, thread).await?;
        let ThreadHooks { hooks, .. } = thread_hooks(
            inner,
            thread,
            (ready.root.clone(), ready.workspace_root.as_deref()),
            discarded(),
        )
        .await?;
        let jev =
            super::CompactionSettings::read(&ready.settings)?.jev(inner.providers.credentials());
        let cancel = CancellationToken::new();
        let first = jev
            .as_ref()
            .map_or(CompactionMethod::Summary, Method::method);
        let instructions = match &hooks {
            Some(hooks) => pre_compact(hooks, first, &cancel).await?,
            None => None,
        };
        let job = || Job {
            model: &ready.model,
            turn: &ready.turn,
            messages: &ready.messages,
            cancel: &cancel,
            instructions: instructions.as_deref(),
            conversation: None,
            long_context: None,
        };
        let mut done = None;
        if let Some(jev) = &jev {
            let compacted = billed(inner, jev, &ready.turn, job()).await?;
            if let Compacted::Failed { message, .. } = &compacted {
                tracing::info!(%message, "jev did not compact; the summary does");
            } else {
                done = Some((jev.method(), compacted));
            }
        }
        let (method, compacted) = match done {
            Some(done) => done,
            None => (
                Summary.method(),
                billed(inner, &Summary, &ready.turn, job()).await?,
            ),
        };
        let marker = record(inner, thread, ready.through, compacted).await?;
        inner.sessions.mark_compacted_between_turns(thread);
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

/// What "Compact Now" compacts: the idle thread's messages through the cut, as the last markers
/// leave them, on the thread's model.
struct Ready {
    root: PathBuf,
    workspace_root: Option<PathBuf>,
    settings: Settings,
    model: TurnModel,
    /// The thread's last turn on the model, which the summary request is billed to.
    turn: Turn,
    messages: Vec<Message>,
    through: MessageId,
}

/// Reads what "Compact Now" compacts, or why there is nothing it can compact.
async fn ready(inner: &Inner, thread: ThreadId) -> Result<Ready, RuntimeError> {
    let (root, workspace_root, transcript) = inner
        .db
        .run(move |db| {
            let record = db.thread(thread)?;
            let root = db.checkout(record.checkout_id)?.root;
            let workspace_root = db.workspace_root(record.workspace_id)?;
            let idle = db.open_turn(thread)?.is_none();
            Ok((
                root,
                workspace_root,
                idle.then(|| db.load_transcript(thread)).transpose()?,
            ))
        })
        .await?;
    let transcript = transcript.ok_or(CompactNowRefusal::TurnRunning)?;
    let last = transcript
        .turns
        .last()
        .map(|record| record.turn.clone())
        .ok_or(CompactNowRefusal::NothingToCompact)?;
    let settings = inner.live_settings(workspace_root.as_deref())?;
    let chosen = model::choose(&inner.providers, &settings, Some(last.model.clone()), None).await?;
    if agents::external(&settings, &chosen.spec.provider)? {
        return Err(CompactNowRefusal::Agent.into());
    }
    let prepared = model::prepare(&inner.providers, &settings, &chosen.spec, chosen.listed).await?;
    let model = prepared.map_err(|failure| CompactNowRefusal::Failed {
        message: failure.message,
    })?;
    let (messages, compactions) = flatten(transcript);
    let at = cut(&messages).ok_or(CompactNowRefusal::NothingToCompact)?;
    let through = messages[at].id;
    let compacted = view::of(messages[..=at].to_vec(), &compactions, None);
    if compacted.through == Some(through) {
        return Err(CompactNowRefusal::NothingToCompact.into());
    }
    Ok(Ready {
        root,
        workspace_root,
        settings,
        model,
        turn: Turn {
            model: chosen.spec.model_ref(),
            ..last
        },
        messages: compacted.messages,
        through,
    })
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
    compacted: Compacted,
) -> Result<Compaction, RuntimeError> {
    let (content, measured) = match compacted {
        Compacted::Done {
            content, measured, ..
        } => (content, measured),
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
        .write(thread, move |db, version| {
            db.record_idle_compaction(thread, through, content.clone(), without_usage, version)
        })
        .await
        .map_err(|error| match error {
            RuntimeError::Db(DbError::ThreadRunning { .. }) => {
                CompactNowRefusal::TurnRunning.into()
            }
            error => error,
        })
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
    turn: &Turn,
    job: Job<'_>,
) -> Result<Compacted, RuntimeError> {
    let requested_at = inner.clock.now();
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
