//! The control of the native subagents (#187): the Stop of the person and the parent agent's
//! `stop_subthread`, and the messages between agents with `send_agent_message`.
//!
//! Cancelling the parent's turn does not stop its native subagents, as the reference's
//! `cancel_turn` (L101): each runs its own turns. The person's Stop, on the card or in the
//! subagent's thread, cancels the turn this runtime runs in the child, or takes the child out of
//! the queue while it waits for a slot; the parent gets the report with `status="cancelled"`. The
//! parent's agent does the same with `stop_subthread`, a tool the reference does not have, for a
//! descendant of its own only (L102).
//!
//! `send_agent_message` delivers a message to `parent`, a child or any thread of the workspace,
//! by its ID or link, and wakes it: the message opens a turn in an idle recipient, or joins its
//! turn under way between rounds (L109). Work a parent hands its own child this way reports back
//! as the first task does.

use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, PoisonError};

use serde::Deserialize;
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId};
use trama_llm::ToolDefinition;

use crate::isolation::tool::IsolationAccess;
use crate::mention_links::THREAD_LINK;
use crate::runtime::WeakRuntime;
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput, parse};
use crate::{InstanceEvent, Runtime, RuntimeError, TurnCancellation};

/// The name of the tool that stops a subthread.
pub const STOP_SUBTHREAD: &str = "stop_subthread";

/// The name of the tool that messages another agent.
pub const SEND_AGENT_MESSAGE: &str = "send_agent_message";

/// The tag of a message from another agent.
const MESSAGE_TAG: &str = "agent-message";

/// The turns this runtime runs, by thread, and the threads a parent agent asked to stop.
#[derive(Debug, Default)]
pub struct RunningTurns {
    turns: Mutex<HashMap<ThreadId, TurnCancellation>>,
    by_agent: Mutex<HashSet<ThreadId>>,
}

impl RunningTurns {
    pub(crate) fn add(&self, thread: ThreadId, cancel: &TurnCancellation) {
        self.turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(thread, cancel.clone());
    }

    pub(crate) fn remove(&self, thread: ThreadId, cancel: &TurnCancellation) {
        let mut turns = self.turns.lock().unwrap_or_else(PoisonError::into_inner);
        if turns.get(&thread).is_some_and(|known| known.same(cancel)) {
            turns.remove(&thread);
        }
    }

    /// Cancels the turn this runtime runs in the thread; `false` when it runs none.
    fn cancel(&self, thread: ThreadId) -> bool {
        let cancel = self
            .turns
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&thread)
            .cloned();
        cancel.inspect(TurnCancellation::cancel).is_some()
    }

    fn mark_agent_stop(&self, thread: ThreadId, by_agent: bool) {
        let mut marked = self.by_agent.lock().unwrap_or_else(PoisonError::into_inner);
        if by_agent {
            marked.insert(thread);
        } else {
            marked.remove(&thread);
        }
    }

    /// Whether a parent agent stopped the turn that just ended in the thread, forgetting it.
    pub(crate) fn take_agent_stop(&self, thread: ThreadId) -> bool {
        self.by_agent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&thread)
    }
}

impl Runtime {
    /// Stops the native subagent of `thread` (#187): cancels the turn this runtime runs in it, or
    /// takes it out of the queue while it waits for a slot, with a cancelled turn and the report
    /// to its parent. Whether anything stopped: nothing does when no turn of it runs here.
    pub(crate) async fn stop_native_subagent(
        &self,
        thread: ThreadId,
        by_agent: bool,
    ) -> Result<bool, RuntimeError> {
        if let Some(waiting) = self.inner.subagent_queue.take_first_task(thread).await {
            self.stop_queued(waiting.parent, thread, by_agent).await?;
            return Ok(true);
        }
        let running = &self.inner.running;
        running.mark_agent_stop(thread, by_agent);
        let stopped = running.cancel(thread);
        if !stopped {
            running.take_agent_stop(thread);
        }
        Ok(stopped)
    }

    /// Ends the start of the child that waited in the queue with a cancelled turn and tells its
    /// parent.
    async fn stop_queued(
        &self,
        parent: ThreadId,
        child: ThreadId,
        by_agent: bool,
    ) -> Result<(), RuntimeError> {
        let model = self.inner.thread_model(parent).await?;
        let recorded = match model {
            Some(model) => {
                self.inner
                    .db
                    .write(child, move |db, version| {
                        db.stop_native_start(child, &model, version)
                    })
                    .await?
            }
            None => false,
        };
        if recorded {
            self.inner
                .events
                .send(InstanceEvent::ThreadChanged { thread: child });
            let content = vec![ContentBlock::Text {
                text: crate::subagents::stopped_start(child, by_agent),
            }];
            self.wake_with_native_report(parent, child, content).await?;
        }
        self.inner.native_started.finish(child);
        Ok(())
    }
}

/// The thread a tool's input names, by its ID or `trama://thread/` link.
fn named_thread(named: &str) -> Result<ThreadId, String> {
    let id = named.trim();
    let id = id.strip_prefix(THREAD_LINK).unwrap_or(id);
    id.parse()
        .map_err(|_| format!("`{named}` is not a thread ID or `trama://thread/` link."))
}

/// The thread and the runtime of the turn the tool runs in.
fn turn_of(access: Option<IsolationAccess>, tool: &str) -> Result<(ThreadId, Runtime), String> {
    let access = access.ok_or_else(|| format!("{tool} runs only in a turn."))?;
    let runtime = access
        .runtime
        .as_ref()
        .and_then(WeakRuntime::upgrade)
        .ok_or_else(|| format!("{tool} is unavailable in this turn"))?;
    Ok((access.thread, runtime))
}

/// The tool `stop_subthread` (L102): the agent stops the turn under way of a descendant of its
/// thread.
pub struct StopSubthread;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct StopInput {
    thread: String,
}

impl Tool for StopSubthread {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: STOP_SUBTHREAD.to_owned(),
            description: STOP_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "thread": { "type": "string", "description": STOP_THREAD_DESCRIPTION },
                },
                "required": ["thread"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["thread"].as_str().unwrap_or_default().to_owned()
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(stop(input, context.isolation).await) })
    }
}

async fn stop(input: Value, access: Option<IsolationAccess>) -> Result<String, String> {
    let input: StopInput = parse(input)?;
    let (caller, runtime) = turn_of(access, STOP_SUBTHREAD)?;
    let target = named_thread(&input.thread)?;
    let (descendant, native) = runtime
        .inner
        .db
        .run(move |db| {
            Ok((
                db.is_descendant(caller, target)?,
                db.native_child(target)?.is_some(),
            ))
        })
        .await
        .map_err(|error| format!("The subthread could not be read: {error}"))?;
    if !descendant {
        return Err(format!(
            "`{target}` is not a subthread of this thread, so it is not stopped here."
        ));
    }
    let stopped = if native {
        runtime.stop_native_subagent(target, true).await
    } else {
        runtime.stop_subagent(target).await
    };
    match stopped {
        Ok(true) => Ok(json!({ "thread_id": target.to_string(), "status": "stopped" }).to_string()),
        Ok(false) => Err(format!(
            "`{target}` has no turn running here, so there is nothing to stop."
        )),
        Err(error) => Err(format!("The subthread was not stopped: {error}")),
    }
}

const STOP_DESCRIPTION: &str = "Stops the turn in progress of a subthread this thread started, \
or of one of its descendants, or takes it out of the queue while it waits to start. Use it when \
the delegated work is no longer needed or went in the wrong direction, not to wait for a result \
or to check on progress. The subthread keeps its conversation and any changes it made; you can \
give it new work with `send_agent_message`. Its report arrives with status `cancelled`.";

const STOP_THREAD_DESCRIPTION: &str =
    "The subthread's ID or `trama://thread/` link, as `spawn_subthread` returned it.";

/// The tool `send_agent_message` (L109), with the reference's description.
pub struct SendAgentMessage;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct MessageInput {
    recipient: String,
    message: String,
}

impl Tool for SendAgentMessage {
    fn definition(&self) -> ToolDefinition {
        ToolDefinition {
            name: SEND_AGENT_MESSAGE.to_owned(),
            description: SEND_DESCRIPTION.to_owned(),
            input_schema: json!({
                "type": "object",
                "properties": {
                    "recipient": { "type": "string", "description": RECIPIENT_DESCRIPTION },
                    "message": { "type": "string", "description": "Exact message to deliver." },
                },
                "required": ["recipient", "message"],
                "additionalProperties": false,
            }),
        }
    }

    fn summary(&self, input: &Value) -> String {
        input["recipient"].as_str().unwrap_or_default().to_owned()
    }

    fn pages_long_output(&self) -> bool {
        false
    }

    fn run(&self, input: Value, context: ToolContext) -> ToolFuture {
        Box::pin(async move { ToolOutput::from(send(input, context.isolation).await) })
    }
}

/// Who a message goes to and what it says of its sender.
struct Delivery {
    recipient: ThreadId,
    /// The sender's title, or its ID when it has none.
    from: String,
    /// Whether the recipient is a native subagent of the sender, whose answer reports back.
    follow_up: bool,
}

async fn send(input: Value, access: Option<IsolationAccess>) -> Result<String, String> {
    let input: MessageInput = parse(input)?;
    let (sender, runtime) = turn_of(access, SEND_AGENT_MESSAGE)?;
    if input.message.trim().is_empty() {
        return Err("`message` must hold the message to deliver.".to_owned());
    }
    let named = input.recipient.trim();
    let named_parent = named == "parent";
    let named = if named_parent {
        None
    } else {
        Some(named_thread(named)?)
    };
    let delivery = runtime
        .inner
        .db
        .run(move |db| {
            let recipient = match named {
                Some(recipient) => recipient,
                None => match db.native_child(sender)? {
                    Some(child) => child.parent,
                    None => return Ok(Err("this thread has no parent to message".to_owned())),
                },
            };
            if recipient == sender {
                return Ok(Err("a thread cannot send a message to itself".to_owned()));
            }
            let from = db.thread(sender)?;
            let Ok(to) = db.thread(recipient) else {
                return Ok(Err(format!(
                    "`{recipient}` is not a thread of this workspace."
                )));
            };
            if to.workspace_id != from.workspace_id {
                return Ok(Err(format!(
                    "`{recipient}` is in another workspace; messages go only to threads of this \
                     workspace."
                )));
            }
            if db.subagent_session(recipient)?.is_some() {
                return Ok(Err(
                    "the recipient is a subagent run by its parent's agent, so it \
                               doesn't accept messages"
                        .to_owned(),
                ));
            }
            let follow_up = db
                .native_child(recipient)?
                .is_some_and(|child| child.parent == sender);
            Ok(Ok(Delivery {
                recipient,
                from: from.title.unwrap_or_else(|| sender.to_string()),
                follow_up,
            }))
        })
        .await
        .map_err(|error| format!("The recipient could not be read: {error}"))??;
    deliver(&runtime, sender, &delivery, &input.message).await?;
    Ok(json!({ "thread_id": delivery.recipient.to_string(), "status": "delivered" }).to_string())
}

/// Puts the message in the recipient's conversation and wakes it. A parent's message to its own
/// subagent waits for the subagent's answer as its report.
async fn deliver(
    runtime: &Runtime,
    sender: ThreadId,
    delivery: &Delivery,
    message: &str,
) -> Result<(), String> {
    let recipient = delivery.recipient;
    let text = format!(
        "<{MESSAGE_TAG} from=\"{}\" sender_id=\"{sender}\">\n{}\n</{MESSAGE_TAG}>",
        delivery.from.replace('"', "'"),
        message.trim_end()
    );
    let expected = if delivery.follow_up {
        runtime
            .inner
            .db
            .write(recipient, move |db, _| db.expect_native_report(recipient))
            .await
            .map_err(|error| format!("The message was not delivered: {error}"))?;
        runtime.inner.native_started.add(sender, recipient);
        true
    } else {
        false
    };
    let woken = runtime
        .wake_thread(recipient, vec![ContentBlock::Text { text }])
        .await;
    if let Err(error) = woken {
        if expected {
            let _ = runtime
                .inner
                .db
                .write(recipient, move |db, _| db.take_native_report(recipient))
                .await;
            runtime.inner.native_started.finish(recipient);
        }
        return Err(format!("The message was not delivered: {error}"));
    }
    Ok(())
}

/// The reference's description (`str@0xaca9ae8`), with Trama's thread links in place of the
/// reference's and without its share IDs, which Trama does not have.
const SEND_DESCRIPTION: &str = "Delivers new information to another agent conversation. The \
call returns after the message is durable in the recipient's conversation. Use `parent` for the \
direct parent, a subthread ID, or any thread in the workspace, named by its thread ID or \
`trama://thread/` link. Do not use this tool for liveness polling. After a subagent sends its \
final response, you can give it follow-up work by sending a message to its existing thread ID. \
This starts another turn in the same conversation, retaining its context.";

const RECIPIENT_DESCRIPTION: &str =
    "`parent`, a subthread ID, or a thread ID or `trama://thread/` link.";

/// The text of a `<agent-message>`'s body and its sender, or `None` for any other text.
pub fn agent_message(text: &str) -> Option<(&str, &str)> {
    let text = text.trim();
    let rest = text.strip_prefix(&format!("<{MESSAGE_TAG} from=\""))?;
    let body = text.strip_suffix(&format!("</{MESSAGE_TAG}>"))?;
    let (from, _) = rest.split_once('"')?;
    let (_, body) = body.split_once(">\n")?;
    Some((from, body.trim_end()))
}
