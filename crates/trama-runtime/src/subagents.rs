//! The native subagents of the Trama agent (#170, #184), as the reference's subthreads.
//!
//! In a provider turn, the agent delegates work with `spawn_subthread`: the tool creates a child
//! thread of kind [`trama_db::ChildKind::NativeSubagent`] in its own isolated copy of the
//! parent's checkout or, with a `shared` profile such as the scout, in the parent's live checkout
//! (L103), sends it the prompt and returns at once, with the child's id, link and status (L105).
//! The profile fixes the child's tools (#185, L106), and the model follows L107. The child works in a provider turn of its own, which the person can open and
//! continue. When the work the parent asked for ends, the child's last assistant message goes to
//! the parent as `<subagent-completion from="…" status="…">`, through the parent's prompt queue:
//! with the parent idle it opens a turn, and with a turn of the parent under way that turn reads
//! it between rounds. The child's changes go back to the parent only through an explicit
//! `merge_checkout` naming the child.
//!
//! The tool enters each turn as `merge_checkout` does (L112, ADR 0007), and not the fixed list of
//! the native tools, and `subagents.delegation` (L108) says whether it shows and which policy the
//! system prompt carries.

use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Map, Value, json};
use tokio::sync::{Notify, mpsc};
use trama_core::{ContentBlock, Message, ModelRef, Role, ThreadId, Turn, TurnId, TurnState};
use trama_db::{Isolation, NativeChild};
use trama_llm::ToolDefinition;

use crate::TurnEvent;
use crate::isolation::tool::IsolationAccess;
use crate::mention_links::THREAD_LINK;
use crate::subagent_models::ListSubagentModels;
use crate::subagent_profiles::{EDITING_TOOLS, Profile, Profiles};
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput, ToolSet, parse};
use crate::{InstanceEvent, Runtime, RuntimeError, Settings, SettingsError};

/// The setting of how readily the agent hands work to subagents (L108).
pub const DELEGATION_SETTING: &str = "subagents.delegation";

/// The name of the tool.
pub const SPAWN_SUBTHREAD: &str = "spawn_subthread";

/// The policy `automatic` puts in the system prompt, the reference's text.
pub const AUTOMATIC_POLICY: &str = "You may use subagents proactively when delegation would \
help; an explicit user request is not required.";

/// The policy `on_request` puts in the system prompt, the reference's text.
pub const ON_REQUEST_POLICY: &str = "Use subagent tools only when the user's current request \
explicitly asks for delegation. Otherwise, complete the work yourself.";

/// What the parent gets from a child that ended its work with no final assistant message (L105).
pub const NO_FINAL_MESSAGE: &str = "The subagent finished without a final assistant message.";

/// What the parent gets from a child the person stopped before it returned (L101).
pub const STOPPED_BY_USER: &str = "The user stopped this subthread before it returned a result. \
Open the subthread to review its progress.";

/// What the parent gets from a child that a parent agent stopped with `stop_subthread` before
/// it returned (#187, L102).
pub const AGENT_STOPPED: &str = "A parent agent stopped this subthread before it returned a \
result. Open the subthread to review its progress.";

/// The refusal of a spawn in a turn that began before the delegation was turned off.
const DELEGATION_CHANGED: &str =
    "subagent delegation changed during this turn; retry the request in a new turn";

/// Why a child whose copy a process that went down was making ends failed (L120).
pub const ISOLATION_INTERRUPTED: &str = "the process that was making the isolated checkout of \
the subthread stopped before the copy was ready";

/// The tag of the report a child sends its parent.
const COMPLETION_TAG: &str = "subagent-completion";

/// How readily the agent hands work to subagents (`subagents.delegation`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delegation {
    /// The subagent tools are left out.
    Never,
    /// Only when the person's request asks for it.
    OnRequest,
    /// Whenever delegation would help, the default.
    #[default]
    Automatic,
}

impl Delegation {
    /// The delegation of the settings; a value of the wrong type is refused with its key.
    pub fn read(settings: &Settings) -> Result<Self, SettingsError> {
        Ok(settings.get(DELEGATION_SETTING)?.unwrap_or_default())
    }

    const fn policy(self) -> Option<&'static str> {
        match self {
            Self::Never => None,
            Self::OnRequest => Some(ON_REQUEST_POLICY),
            Self::Automatic => Some(AUTOMATIC_POLICY),
        }
    }
}

/// What the subagent tools of a turn are, fixed when the turn starts so its rounds offer the
/// same tools (L112): the delegation, the profile of the thread when it is a native subagent,
/// which keeps the tools the child was made with, and the profiles the parent can pick.
#[derive(Debug, Clone, Default)]
pub struct TurnSubagents {
    pub delegation: Delegation,
    /// The profile of the thread, when it is a native subagent.
    profile: Option<String>,
    /// The parent of the thread, when it is a native subagent, which its hooks name apart from
    /// its own session (L118).
    parent: Option<ThreadId>,
    /// The catalog of the `profile` parameter of `spawn_subthread`.
    catalog: String,
}

impl TurnSubagents {
    /// The subagent tools of a turn of the thread with these settings; a profile that does not
    /// hold leaves the catalog with the built-ins, and the spawn refuses with why.
    pub fn read(settings: &Settings, child: Option<&NativeChild>) -> Result<Self, SettingsError> {
        Ok(Self {
            delegation: Delegation::read(settings)?,
            profile: child.map(|child| child.profile.clone()),
            parent: child.map(|child| child.parent),
            catalog: Profiles::read(settings).unwrap_or_default().catalog(),
        })
    }

    /// The profile id of the thread when it is a native subagent, the matcher of its
    /// `SubagentStart` and `SubagentStop` hooks (L110).
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_deref()
    }

    /// The parent of the thread when it is a native subagent.
    pub const fn parent(&self) -> Option<ThreadId> {
        self.parent
    }
}

/// The field of the hook input with the session of a native child's parent (L118): the child's
/// hooks have their own `session_id` and `transcript_path`, as each thread is a session (I08).
pub const PARENT_SESSION_FIELD: &str = "trama_parent_session_id";

/// The native child identity used by `SubagentStart` and `SubagentStop` (L110).
pub fn agent_fields(thread: ThreadId, profile: &str) -> Map<String, Value> {
    Map::from_iter([
        ("agent_id".to_owned(), thread.to_string().into()),
        ("agent_type".to_owned(), profile.into()),
    ])
}

/// The turn's tools for the thread's profile (#185, L106): without the editing tools in a scout
/// or a reviewer, with `send_agent_message` in every turn, as the reference (#187, L109), and
/// with `spawn_subthread`, `list_subagent_models` and `stop_subthread` unless the delegation is
/// `never` or the thread is a scout.
pub fn offered(tools: Arc<ToolSet>, turn: &TurnSubagents) -> Arc<ToolSet> {
    let profile = turn.profile.as_deref();
    let mut tools = Arc::new(tools.plus(vec![Arc::new(crate::subagent_control::SendAgentMessage)]));
    if profile.is_some_and(|profile| !crate::subagent_profiles::edits(profile)) {
        let kept = EDITING_TOOLS
            .iter()
            .fold(tools.plus(Vec::new()), |set, name| set.without(name));
        tools = Arc::new(kept);
    }
    if turn.delegation == Delegation::Never
        || profile.is_some_and(|profile| !crate::subagent_profiles::spawns(profile))
    {
        return tools;
    }
    Arc::new(tools.plus(vec![
        Arc::new(SpawnSubthread {
            catalog: turn.catalog.clone(),
        }),
        Arc::new(ListSubagentModels),
        Arc::new(crate::subagent_control::StopSubthread),
    ]))
}

/// The sections of the system prompt about subagents: the delegation policy and, in a native
/// subagent's thread, where it stands, how its result reaches its parent and the instructions of
/// its profile. They stay the same within the thread unless the settings change, so the cache
/// prefix does not change (ADR 0007).
pub fn sections(
    turn: &TurnSubagents,
    child: Option<&NativeChild>,
    profile: Option<&Profile>,
) -> Vec<String> {
    let mut sections = Vec::new();
    let spawns = child.is_none_or(|child| crate::subagent_profiles::spawns(&child.profile));
    if spawns && let Some(policy) = turn.delegation.policy() {
        sections.push(format!("## Subagents\n\n{policy}"));
    }
    if let Some(child) = child {
        let checkout = if child.shared {
            "You work in the parent's live checkout. Your checkout is shared with the parent, so \
             do not perform edits, checkout changes, or other side effects unless explicitly \
             requested."
        } else {
            "You work in an isolated copy of the parent's checkout: your edits do not reach the \
             parent's folder until the parent merges them with `merge_checkout`. In a git \
             repository, commit your work on this checkout's branch before you finish, so the \
             merge takes it."
        };
        sections.push(format!(
            "## Subthread\n\nYou are working in a Trama subthread. Its parent thread ID is `{}`. \
             {checkout}\n\nFor agent-requested work, your final assistant message is \
             delivered to your parent automatically, so make it a self-contained account of the \
             result.",
            child.parent
        ));
        if let Some(prompt) = profile.and_then(|profile| profile.prompt.as_deref()) {
            sections.push(format!("## Subagent profile\n\n{}", prompt.trim()));
        }
    }
    sections
}

/// What the parent asks of a new subthread.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SpawnRequest {
    /// The child's task, with the context it needs.
    pub prompt: String,
    /// The child's title; without one, the title comes from the task as any thread's.
    pub title: Option<String>,
    /// The profile, `worker` when `None`.
    pub profile: Option<String>,
    /// The exact model selector the person asked for, or `None` for the parent's model.
    pub model: Option<String>,
}

impl SpawnRequest {
    /// A request for the task.
    pub fn new(prompt: impl Into<String>) -> Self {
        Self {
            prompt: prompt.into(),
            ..Self::default()
        }
    }

    #[must_use]
    pub fn with_title(mut self, title: impl Into<String>) -> Self {
        self.title = Some(title.into());
        self
    }

    #[must_use]
    pub fn with_profile(mut self, profile: impl Into<String>) -> Self {
        self.profile = Some(profile.into());
        self
    }
}

/// Where a new child works: in the parent's live checkout, or in a copy of where the parent
/// works, made from its isolation if it has one (L103).
enum ChildCheckout {
    Shared,
    Copy(Option<Isolation>),
}

/// How the start of a child a spawn created went, the `status` the tool gives the model (L105).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SpawnStatus {
    /// The child's turn started.
    Started,
    /// The child waits in the queue for a slot of the limits (L104), shown as "Queued".
    Queued,
    /// The child exists, but its copy or its turn could not start, for this reason.
    StartFailed(String),
}

impl SpawnStatus {
    const fn name(&self) -> &'static str {
        match self {
            Self::Started => "started",
            Self::Queued => "queued",
            Self::StartFailed(_) => "start_failed",
        }
    }
}

/// The child a spawn created and how its start went.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Spawned {
    pub thread: ThreadId,
    pub status: SpawnStatus,
}

impl Spawned {
    /// Whether the child waits in the queue for a slot of the limits (L104).
    pub const fn queued(&self) -> bool {
        matches!(self.status, SpawnStatus::Queued)
    }

    /// Why the child did not start, if it did not.
    pub fn start_failed(&self) -> Option<&str> {
        match &self.status {
            SpawnStatus::StartFailed(reason) => Some(reason),
            SpawnStatus::Started | SpawnStatus::Queued => None,
        }
    }

    /// What the tool gives back to the model: the id, the link and the status, as the
    /// reference's.
    fn for_model(&self) -> String {
        let mut result = json!({
            "thread_id": self.thread.to_string(),
            "url": format!("{THREAD_LINK}{}", self.thread),
            "status": self.status.name(),
        });
        if let SpawnStatus::StartFailed(error) = &self.status {
            result["error"] = json!(error);
        }
        result.to_string()
    }
}

/// The child and the status a `spawn_subthread` result names, from the text the tool gave the
/// model, which hooks or a notice may follow; `None` for any other output.
pub fn spawn_result(content: &str) -> Option<(ThreadId, SpawnStatus)> {
    let result = serde_json::Deserializer::from_str(content)
        .into_iter::<Value>()
        .next()?
        .ok()?;
    let url = result["url"].as_str()?;
    let thread: ThreadId = result["thread_id"].as_str()?.parse().ok()?;
    if url != format!("{THREAD_LINK}{thread}") {
        return None;
    }
    let status = match result["status"].as_str()? {
        "started" => SpawnStatus::Started,
        "queued" => SpawnStatus::Queued,
        "start_failed" => {
            SpawnStatus::StartFailed(result["error"].as_str().unwrap_or_default().to_owned())
        }
        _ => return None,
    };
    Some((thread, status))
}

pub use trama_db::NativeSubagent;

/// The native subagents this runtime started or took over from a process that went down, with
/// their parents, for [`Runtime::wait_subagents`].
#[derive(Debug, Default)]
pub struct Started {
    children: Mutex<HashMap<ThreadId, ThreadId>>,
    resumes: Mutex<HashSet<ThreadId>>,
    wakes: Mutex<HashMap<TurnId, ThreadId>>,
    finished: Notify,
}

impl Started {
    pub(crate) fn add(&self, parent: ThreadId, child: ThreadId) {
        self.children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(child, parent);
    }

    /// Tells [`Runtime::wait_subagents`] that work of the child ended here; the database says
    /// whether the child still owes its parent anything.
    pub(crate) fn finish(&self, child: ThreadId) {
        let tracked = self
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(&child);
        if self.remove_resume(child) || tracked {
            self.finished.notify_waiters();
        }
    }

    pub(crate) fn add_resume(&self, child: ThreadId) {
        self.resumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(child);
    }

    pub(crate) fn finish_resume(&self, child: ThreadId) {
        if self.remove_resume(child) {
            self.finished.notify_waiters();
        }
    }

    fn remove_resume(&self, child: ThreadId) -> bool {
        self.resumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&child)
    }

    pub(crate) fn add_wake(&self, thread: ThreadId, turn: TurnId) {
        self.wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(turn, thread);
    }

    pub(crate) fn finish_wake(&self, turn: TurnId) {
        let removed = self
            .wakes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&turn);
        if removed.is_some() {
            self.finished.notify_waiters();
        }
    }

    fn has_pending_turns(&self) -> bool {
        let has_resumes = !self
            .resumes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .is_empty();
        has_resumes
            || !self
                .wakes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
    }

    fn all(&self) -> Vec<(ThreadId, ThreadId)> {
        self.children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(child, parent)| (*child, *parent))
            .collect()
    }

    fn threads(&self) -> HashSet<ThreadId> {
        let mut threads: HashSet<_> = self
            .children
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .flat_map(|(child, parent)| [*child, *parent])
            .collect();
        threads.extend(
            self.resumes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .iter()
                .copied(),
        );
        threads.extend(
            self.wakes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .values()
                .copied(),
        );
        threads
    }
}

impl Runtime {
    /// Hands the local CLI the turns it must follow for requests from delegated work.
    pub fn take_native_turns(&self) -> Vec<crate::TurnHandle> {
        self.inner
            .native_started
            .threads()
            .into_iter()
            .filter_map(|thread| self.take_woken_turn(thread))
            .collect()
    }

    /// Starts a native subagent of `parent` (#184, #185): a child thread with the profile, in
    /// its own isolated copy of the parent's checkout or, with a `shared` profile, in the parent's
    /// live checkout (L103), whose first turn runs the request's prompt in this runtime with the
    /// model of L107. Returns once the child exists: when its copy or its turn could not start,
    /// the child stays, and [`Spawned::start_failed`] says why (L105). A profile that is not one,
    /// a model that is unavailable or a selector that is not one refuses before any child is
    /// made.
    pub async fn spawn_subagent(
        &self,
        parent: ThreadId,
        request: SpawnRequest,
    ) -> Result<Spawned, RuntimeError> {
        // A cancelled caller must not interrupt an admission already taken from the queue.
        let runtime = self.clone();
        tokio::spawn(async move {
            Box::pin(runtime.spawn_subagent_in_background(parent, request)).await
        })
        .await
        .map_err(|error| RuntimeError::SubagentRefused {
            reason: format!("The subthread could not be started: {error}"),
        })?
    }

    async fn spawn_subagent_in_background(
        &self,
        parent: ThreadId,
        request: SpawnRequest,
    ) -> Result<Spawned, RuntimeError> {
        let refused = |reason: String| RuntimeError::SubagentRefused { reason };
        let (root, mother) = self
            .inner
            .db
            .run(move |db| {
                let root = db.workspace_root(db.thread(parent)?.workspace_id)?;
                Ok((root, db.native_child(parent)?))
            })
            .await?;
        if let Some(mother) =
            mother.filter(|mother| !crate::subagent_profiles::spawns(&mother.profile))
        {
            return Err(refused(format!(
                "a subthread of the `{}` profile cannot start subthreads",
                mother.profile
            )));
        }
        let settings = self.inner.live_settings(root.as_deref())?;
        crate::subagent_queue::refuse_paused(self.inner.subagent_limits(root.as_deref())?)?;
        let profiles = Profiles::read(&settings).map_err(|error| refused(error.to_string()))?;
        let profile = profiles
            .get(request.profile.as_deref())
            .map_err(refused)?
            .clone();
        let model = self
            .subagent_model(parent, request.model.as_deref(), &profile, &settings)
            .await?;
        let (child, checkout) = self
            .create_child(parent, &request, &profile, &model)
            .await?;
        self.inner.native_started.add(parent, child.id);
        let status = self
            .start_child(&child, checkout, request.prompt, model)
            .await;
        crate::inbox::notify(
            &self.inner,
            InstanceEvent::ThreadCreated {
                thread: child.id,
                workspace: child.workspace_id,
            },
        )
        .await;
        self.inner
            .events
            .send(InstanceEvent::ThreadChanged { thread: parent });
        Ok(Spawned {
            thread: child.id,
            status,
        })
    }

    /// Creates the child's thread with the profile: in the parent's live checkout for a shared
    /// one, or with its task queued as `isolating` while its copy is made, so a process that goes
    /// down meanwhile leaves the child for the recovery to end (L120). Returns where the copy
    /// comes from, when the child needs one.
    async fn create_child(
        &self,
        parent: ThreadId,
        request: &SpawnRequest,
        profile: &Profile,
        model: &(ModelRef, crate::owner::Prepared),
    ) -> Result<(trama_core::Thread, ChildCheckout), RuntimeError> {
        let inner = Arc::clone(&self.inner);
        let title = request.title.clone();
        let (id, shared) = (profile.id.clone(), profile.shared());
        let (task, chosen) = (request.prompt.clone(), model.0.clone());
        self.inner
            .db
            .write(parent, move |db, version| {
                let mother = db.thread(parent)?;
                let root = db.workspace_root(mother.workspace_id)?;
                let automatic = crate::compaction::automatic_default(&inner, root.as_deref());
                if shared {
                    let child = db.create_native_child(
                        parent,
                        &id,
                        true,
                        title.as_deref(),
                        version,
                        automatic,
                    )?;
                    return Ok((child, ChildCheckout::Shared));
                }
                let source = db.working_isolation(parent)?;
                let child = db.create_isolating_native_child(
                    (parent, &id, title.as_deref()),
                    (&task, &chosen),
                    (inner.owner, inner.lease.ttl),
                    version,
                    automatic,
                )?;
                Ok((child, ChildCheckout::Copy(source)))
            })
            .await
    }

    /// Makes the child's copy, when it needs one, and queues its task for a slot; a child that
    /// cannot start keeps a failed turn with why.
    async fn start_child(
        &self,
        child: &trama_core::Thread,
        checkout: ChildCheckout,
        prompt: String,
        model: (ModelRef, crate::owner::Prepared),
    ) -> SpawnStatus {
        let isolated = match checkout {
            ChildCheckout::Shared => Ok(()),
            ChildCheckout::Copy(source) => {
                // Keeps the claim on the child alive while the copy takes.
                self.drive_subagents();
                self.isolate_child(child, source).await
            }
        };
        let chosen = model.0.clone();
        let started = match isolated {
            Ok(()) => self.enqueue_subagent(child.id, prompt, model).await,
            Err(reason) => Err(reason),
        };
        match started {
            Ok(true) => SpawnStatus::Started,
            Ok(false) => SpawnStatus::Queued,
            Err(reason) => {
                self.record_start_failure(child.id, chosen, &reason, false)
                    .await;
                self.inner.native_started.finish(child.id);
                SpawnStatus::StartFailed(reason)
            }
        }
    }

    /// Leaves in the child that did not start a failed turn with the reason, so it shows as
    /// failed rather than waiting, unless a turn of it ran already.
    pub(crate) async fn record_start_failure(
        &self,
        child: ThreadId,
        model: ModelRef,
        reason: &str,
        report_pending: bool,
    ) -> Option<TurnId> {
        let message = reason.to_owned();
        let owner = self.inner.owner;
        let recorded = self
            .inner
            .db
            .write(child, move |db, version| {
                db.fail_native_start(child, &model, &message, (report_pending, owner), version)
            })
            .await;
        match recorded {
            Ok(Some(turn)) => {
                self.inner
                    .events
                    .send(InstanceEvent::ThreadChanged { thread: child });
                Some(turn)
            }
            Ok(None) => None,
            Err(error) => {
                tracing::warn!(%child, %error, "the failed start was not recorded");
                None
            }
        }
    }

    /// The native subagents of the thread (#184), the oldest first, with how far each went, for
    /// the cards of the parent's transcript.
    pub async fn native_subagents(
        &self,
        parent: ThreadId,
    ) -> Result<Vec<NativeSubagent>, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.native_subagents(parent))
            .await
    }

    /// Gives an imported worker its first copy before a prompt can run in its checkout.
    pub(crate) async fn isolate_imported_child(
        &self,
        thread: ThreadId,
    ) -> Result<(), RuntimeError> {
        if !self
            .inner
            .db
            .run(move |db| db.is_imported_thread(thread))
            .await?
        {
            return Err(RuntimeError::NotIsolated { thread });
        }
        let _lock = crate::isolation::wait_checkout_lock(&self.inner, thread).await?;
        let Some((child, source)) = self
            .inner
            .db
            .run(move |db| {
                let Some(native) = db.native_child(thread)? else {
                    return Ok(None);
                };
                let mut child = db.thread(thread)?;
                if native.shared
                    || child.archived
                    || db.imported_read_only(thread)?.is_some()
                    || db.isolation(thread)?.is_some()
                    || db.open_turn(thread)?.is_some()
                {
                    return Ok(None);
                }
                child.checkout_id = db.thread(native.parent)?.checkout_id;
                Ok(Some((child, db.working_isolation(native.parent)?)))
            })
            .await?
        else {
            return Ok(());
        };
        self.isolate_child(&child, source)
            .await
            .map_err(|reason| RuntimeError::IsolationRefused { thread, reason })?;
        self.inner
            .events
            .send(InstanceEvent::ThreadChanged { thread });
        Ok(())
    }

    /// Gives the child its copy of the parent's checkout, from where the parent works now, or
    /// says why it could not.
    async fn isolate_child(
        &self,
        child: &trama_core::Thread,
        source: Option<Isolation>,
    ) -> Result<(), String> {
        let (events, mut notices) = mpsc::unbounded_channel();
        let made = crate::isolation::fork_copy(&self.inner, child, source, &events).await;
        drop(events);
        let mut shown = Vec::new();
        while let Some(event) = notices.recv().await {
            if let TurnEvent::IsolationNotice { notice } = event {
                shown.push(notice);
            }
        }
        match made {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(format!(
                "the isolated checkout of the subthread could not be made: {}",
                shown.join("; ")
            )),
            Err(error) => Err(format!(
                "the isolated checkout of the subthread could not be made: {error}"
            )),
        }
    }

    /// Waits until the native subagents this runtime started, or took over from a process that
    /// went down, have ended the work their parents asked for, and the parents have no turn
    /// open, as the one a report opens: what `trama run` waits for before it leaves. The
    /// database says what a child still owes, whichever process ended its work (#189), and the
    /// children this runtime queued are admitted meanwhile.
    pub async fn wait_subagents(&self) {
        let mut events = self.inner.events.subscribe();
        Box::pin(self.recover_before_waiting()).await;
        loop {
            let finished = self.inner.native_started.finished.notified();
            let started = self.inner.native_started.all();
            let pending_turns = self.inner.native_started.has_pending_turns();
            let owner = self.inner.owner;
            let busy = pending_turns
                || matches!(
                    self.inner
                        .db
                        .run(move |db| {
                            Ok(db.claimed_subagent_work_pending(owner)?
                                || db.tracked_subagent_work_pending(&started)?)
                        })
                        .await,
                    Ok(true)
                );
            if !busy {
                return;
            }
            self.drive_subagents();
            tokio::select! {
                () = finished => {}
                () = tokio::time::sleep(crate::subagent_queue::RECHECK) => {}
                turn_ended = wait_for_turn_end(&mut events) => {
                    if !turn_ended {
                        return;
                    }
                }
            }
        }
    }
}

async fn wait_for_turn_end(events: &mut tokio::sync::broadcast::Receiver<InstanceEvent>) -> bool {
    loop {
        match events.recv().await {
            Ok(InstanceEvent::TurnEnded { .. })
            | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => return true,
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return false,
        }
    }
}

/// Delivers the delegated turn's last assistant message before running any following turns.
pub async fn turn_ended(runtime: &Runtime, turn: &Turn) {
    let inner = &runtime.inner;
    let thread = turn.thread_id;
    let id = turn.id;
    let cancelled = turn.state == TurnState::Cancelled;
    let report = inner
        .db
        .run(move |db| {
            let Some(parent) = db.native_report_parent(id)? else {
                return Ok(None);
            };
            let by_agent = cancelled && db.native_stop_by_agent(id)?;
            let start_failed = db.native_start_failed(id)?;
            Ok(Some((
                parent,
                db.turn_messages(id)?,
                by_agent,
                start_failed,
            )))
        })
        .await;
    let (parent, messages, by_agent, start_failed) = match report {
        Ok(Some(found)) => found,
        Ok(None) => return,
        Err(error) => {
            tracing::warn!(%thread, %error, "the report of the subthread could not be read");
            return;
        }
    };
    let content = vec![ContentBlock::Text {
        text: match &turn.state {
            TurnState::Failed { message, .. } if start_failed => failed_start(thread, message),
            state => completion(thread, state, &messages, by_agent),
        },
    }];
    if let Err(error) = runtime.wake_with_native_report(parent, id, content).await {
        tracing::warn!(%thread, %parent, %error, "the report of the subthread was not delivered");
    }
}

/// The `<subagent-completion>` of the child's delegated turn; a cancelled one says who stopped it.
fn completion(child: ThreadId, state: &TurnState, messages: &[Message], by_agent: bool) -> String {
    let (status, body) = match state {
        TurnState::Cancelled => ("cancelled", stopped_by(by_agent).to_owned()),
        TurnState::Failed { .. } => ("failed", final_message(messages)),
        _ => ("completed", final_message(messages)),
    };
    let mut text = format!("<{COMPLETION_TAG} from=\"{child}\" status=\"{status}\">\n");
    let _ = write!(text, "{}\n</{COMPLETION_TAG}>", body.trim_end());
    text
}

/// Why the child stopped before it returned: the person's Stop or a parent agent's
/// `stop_subthread`.
const fn stopped_by(by_agent: bool) -> &'static str {
    if by_agent {
        AGENT_STOPPED
    } else {
        STOPPED_BY_USER
    }
}

/// The `<subagent-completion>` of a child from the queue whose turn could not start.
fn failed_start(child: ThreadId, reason: &str) -> String {
    format!("<{COMPLETION_TAG} from=\"{child}\" status=\"failed\">\n{reason}\n</{COMPLETION_TAG}>")
}

/// The text of the last assistant message of the turn, or [`NO_FINAL_MESSAGE`].
fn final_message(messages: &[Message]) -> String {
    messages
        .iter()
        .rev()
        .find(|message| message.role == Role::Assistant)
        .map(|message| {
            message
                .content
                .iter()
                .filter_map(|block| match block {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .filter(|text| !text.trim().is_empty())
        .unwrap_or_else(|| NO_FINAL_MESSAGE.to_owned())
}

/// What the transcript shows of a `<subagent-completion>`: "Subthread completed", "Subthread
/// failed" or "Subthread stopped"; `None` for any other text.
pub fn subagent_update(text: &str) -> Option<&'static str> {
    let text = text.trim();
    let rest = text.strip_prefix(&format!("<{COMPLETION_TAG} "))?;
    if !text.ends_with(&format!("</{COMPLETION_TAG}>")) {
        return None;
    }
    let (attributes, _) = rest.split_once('>')?;
    let status = attributes.split_once("status=\"")?.1.split_once('"')?.0;
    match status {
        "completed" => Some("Subthread completed"),
        "failed" => Some("Subthread failed"),
        "cancelled" => Some("Subthread stopped"),
        _ => None,
    }
}

/// The tool `spawn_subthread`, with the catalog of the profiles the parent can pick.
pub struct SpawnSubthread {
    catalog: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    prompt: String,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    profile: Option<String>,
    #[serde(default)]
    model: Option<String>,
}

impl Tool for SpawnSubthread {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: SPAWN_SUBTHREAD.to_owned(),
            description: SPAWN_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "prompt": { "type": "string", "description": PROMPT_DESCRIPTION },
                    "title": { "type": "string", "description": TITLE_DESCRIPTION },
                    "profile": {
                        "type": "string",
                        "description": format!("{PROFILE_DESCRIPTION}\n{}", self.catalog),
                    },
                    "model": { "type": "string", "description": MODEL_DESCRIPTION },
                },
                "required": ["prompt"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["title"]
            .as_str()
            .or_else(|| input["prompt"].as_str())
            .unwrap_or_default()
            .lines()
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(spawn(input, context.isolation).await) })
    }
}

async fn spawn(input: Value, access: Option<IsolationAccess>) -> Result<String, String> {
    let input: Input = parse(input)?;
    let access = access.ok_or_else(|| "spawn_subthread runs only in a turn.".to_owned())?;
    let runtime = access
        .runtime
        .as_ref()
        .and_then(crate::runtime::WeakRuntime::upgrade)
        .ok_or_else(|| "subagent spawning is unavailable in this turn".to_owned())?;
    let delegation = access
        .inner
        .live_settings(access.settings_root.as_deref())
        .ok()
        .and_then(|settings| Delegation::read(&settings).ok())
        .unwrap_or_default();
    if delegation == Delegation::Never {
        return Err(DELEGATION_CHANGED.to_owned());
    }
    if input.prompt.trim().is_empty() {
        return Err("`prompt` must hold the task for the subthread.".to_owned());
    }
    let request = SpawnRequest {
        prompt: input.prompt,
        title: input.title.filter(|title| !title.trim().is_empty()),
        profile: input.profile,
        model: input.model.filter(|model| !model.trim().is_empty()),
    };
    match runtime.spawn_subagent(access.thread, request).await {
        Ok(spawned) => Ok(spawned.for_model()),
        Err(RuntimeError::SubagentRefused { reason }) => Err(reason),
        Err(error) => Err(format!("The subthread was not created: {error}")),
    }
}

/// The reference's description of `spawn_subthread`, with Trama's `merge_checkout` in place of
/// the reference's `merge_worktrees`.
const SPAWN_DESCRIPTION: &str = "Starts an independent background subthread for delegated \
work.\nDelegate when the work splits into independent parts that can run at the same time, or \
when a fresh context is the point: reviewing your own change, or exploring a large unfamiliar \
area whose details you do not need in this thread. Keep the work here when the next step depends \
on the result, when it needs the context already in this thread, or when doing it yourself would \
take less effort than writing a self-contained task. Handing off the next dependent step is not \
parallelism; it only adds a round trip.\nFollow any stricter subthread delegation policy in the \
system prompt; in on-request mode, do not delegate unless the user explicitly asks.\nThis call \
returns when the task is accepted, not when it finishes. The child owns the assignment until its \
final message arrives automatically. Continue other independent work without duplicating its \
assignment. If no other work remains, end your turn. The subthread will wake you when it \
finishes. Do not sleep, poll, or send messages asking for status.\nThe child is an interactive \
thread with a fresh conversation. It does not inherit this conversation; include the task \
context in the prompt.\nIts profile determines whether it receives separate worktrees \
(`isolated`) or uses your live worktrees and checkout (`shared`).\nFor separate worktrees, use \
`merge_checkout` to pull the child's changes. Shared-worktree changes are already visible here; \
stopping or failing does not undo them.\nHumans can open the child and continue the \
conversation. Use `send_agent_message` with its thread ID to communicate or give it follow-up \
work after its final response. Follow-up messages start another turn in the same conversation, \
retaining its context. Spawning does not change which thread the user is viewing.\nPick \
`profile` by the work: `worker` implements changes, `scout` gathers information, and `reviewer` \
verifies work already in the worktrees. Profiles supply tool permissions and configured models; \
omit `model` unless the user requests one. Scout and Reviewer have terminal and web access but \
no file-editing tools.\nSubthreads can create children, whose reports go to their immediate \
parent. Within a subthread, do the work directly unless another subthread provides meaningful \
parallelization or isolation. Avoid recursively subdividing small tasks.\nIf status is \
`start_failed`, the child exists: report its ID and error rather than creating a \
replacement.\nUse the returned URL unchanged to link to the child.";

const PROMPT_DESCRIPTION: &str = "Complete, self-contained task for the child, including the \
context needed to carry it out. Format the task so people monitoring the delegation can scan it \
easily. Use paragraphs, lists, or sections when they improve readability, and do not compress a \
complex assignment into a dense paragraph. Refer to checkouts by name, never by UUID or link.";

const TITLE_DESCRIPTION: &str = "Optional 3-7 word title phrased like a git commit subject line: \
imperative mood (\"Audit API retry handling\", not \"Auditing Retry Handling\"), sentence case \
(capitalize only the first word and proper nouns or identifiers), and no trailing period or \
other punctuation outside identifiers. Omit it when the task itself is descriptive.";

const PROFILE_DESCRIPTION: &str = "Which kind of subthread to start: `worker`, `scout`, \
`reviewer`, or a user-defined profile. Omit to use `worker`.";

const MODEL_DESCRIPTION: &str = "Exact model selector only when the user requests one; otherwise \
use the profile's configured model. Accepts `model-id`, `provider/model-id`, and an optional \
`[effort=<level>]` suffix.";
