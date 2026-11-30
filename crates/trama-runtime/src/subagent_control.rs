//! The control of the native subagents (#187): the Stop of the person and the parent agent's
//! `stop_subthread`, and the messages between agents with `send_agent_message`.
//!
//! Cancelling the parent's turn does not stop its native subagents, as the reference's
//! `cancel_turn` (L101): each runs its own turns. The person's Stop, on the card or in the
//! subagent's thread, cancels the turn in the child, or takes the child out of
//! the queue while it waits for a slot; the parent gets the report with `status="cancelled"`. The
//! parent's agent does the same with `stop_subthread`, a tool the reference does not have, for a
//! native descendant of its own only (L102, L124): the subagent of an external agent stays with
//! the person's Stop.
//!
//! `send_agent_message` delivers a message to `parent`, a child or any thread of the workspace,
//! by its ID or link, and wakes it: the message opens a turn in an idle recipient, or joins its
//! turn under way between rounds (L109). Work a parent hands its own child this way reports back
//! as the first task does.

use serde::Deserialize;
use serde_json::{Value, json};
use trama_core::{ContentBlock, ThreadId};
use trama_llm::ToolDefinition;

use crate::isolation::tool::IsolationAccess;
use crate::mention_links::THREAD_LINK;
use crate::runtime::WeakRuntime;
use crate::tools::{Tool, ToolContext, ToolFuture, ToolOutput, parse};
use crate::{Runtime, RuntimeError};

/// The name of the tool that stops a subthread.
pub const STOP_SUBTHREAD: &str = "stop_subthread";

/// The name of the tool that messages another agent.
pub const SEND_AGENT_MESSAGE: &str = "send_agent_message";

/// The tag of a message from another agent.
const MESSAGE_TAG: &str = "agent-message";

impl Runtime {
    /// Requests a stop of the native subagent through the database shared by its executors.
    pub(crate) async fn stop_native_subagent(
        &self,
        child: ThreadId,
        by_agent: bool,
    ) -> Result<bool, RuntimeError> {
        self.inner
            .db
            .run(move |db| db.request_native_stop(child, by_agent))
            .await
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

/// The tool `stop_subthread` (L102, L124): the agent stops the turn under way of a native
/// descendant of its thread.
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
    // The external agent runs its own subagents, which the person stops (L124).
    if !native {
        return Err(format!(
            "`{target}` is a subagent run by an external agent, not a subthread, so \
             stop_subthread cannot stop it; the person can stop it with Stop Subagent."
        ));
    }
    match runtime.stop_native_subagent(target, true).await {
        Ok(true) => Ok(json!({ "thread_id": target.to_string(), "status": "stopped" }).to_string()),
        Ok(false) => Err(format!("`{target}` has no active subagent work to stop.")),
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
                // Only a subthread has a parent to message (L109); a fork does not.
                None => match db.subagent_parent(sender)? {
                    Some(parent) => parent,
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
            Ok(Ok(Delivery {
                recipient,
                from: from.title.unwrap_or_else(|| sender.to_string()),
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
        "<{MESSAGE_TAG} from=\"{}\" sender_id=\"{sender}\">\n{message}\n</{MESSAGE_TAG}>",
        delivery.from.replace('"', "'")
    );
    runtime
        .wake_with_agent_message(sender, recipient, vec![ContentBlock::Text { text }])
        .await
        .map_err(|error| format!("The message was not delivered: {error}"))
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
    let rest = rest.strip_suffix(&format!("</{MESSAGE_TAG}>"))?;
    let (from, rest) = rest.split_once('"')?;
    let (_, body) = rest.split_once(">\n")?;
    Some((from, body.trim_end()))
}
