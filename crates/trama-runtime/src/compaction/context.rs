//! How much of the model's context window the thread uses (#151), for the composer bar's ring
//! and its "View Context Breakdown".
//!
//! The use comes from the usage the database keeps of each request: the tokens of the thread's
//! last conversation request, with its response. A compaction after that request lowers it: what
//! the request carried besides the messages (the system prompt and the tool definitions) stays,
//! and the messages count as the thread reads now, from the markers. The breakdown splits the use
//! by what the request carries, with the messages at the local estimate of 4 bytes per token.

use trama_core::{
    Compaction, ContentBlock, Message, ModelRef, Purpose, Role, ThreadId, Timestamp, TokenUsage,
};

use super::view::{self, SUMMARY_INTRO};
use super::{flatten, trigger};
use crate::{Runtime, RuntimeError, agents, model};

/// The use of the thread's context window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextUsage {
    /// The tokens the next request carries, as far as the usage tells; `None` before the thread's
    /// first measured request.
    pub used: Option<u64>,
    /// The context window of the thread's model, when its provider's catalog tells it. An
    /// external agent keeps its own.
    pub window: Option<u64>,
    /// The model of the thread's last turn.
    pub model: Option<ModelRef>,
    pub breakdown: ContextBreakdown,
}

/// The use split by what the request carries, in tokens. The parts add up to the use.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextBreakdown {
    /// What the request carries besides the messages: the system prompt and the tool
    /// definitions.
    pub system_and_tools: u64,
    pub user_messages: u64,
    pub assistant_prose: u64,
    pub tool_inputs: u64,
    pub tool_outputs: u64,
    pub thinking: u64,
    /// The summary that replaces the compacted part of the thread.
    pub compaction: u64,
}

impl ContextBreakdown {
    const fn messages(&self) -> u64 {
        self.user_messages
            + self.assistant_prose
            + self.tool_inputs
            + self.tool_outputs
            + self.thinking
            + self.compaction
    }

    fn add(&mut self, role: Role, block: &ContentBlock) {
        let tokens = estimate(block);
        let part = match block {
            ContentBlock::Text { text } if text.starts_with(SUMMARY_INTRO) => &mut self.compaction,
            ContentBlock::ToolUse { .. } => &mut self.tool_inputs,
            ContentBlock::ToolResult { .. } => &mut self.tool_outputs,
            ContentBlock::Thinking(_) => &mut self.thinking,
            _ if !block.reaches_model() => return,
            _ => match role {
                Role::Assistant => &mut self.assistant_prose,
                Role::User | Role::System => &mut self.user_messages,
            },
        };
        *part += tokens;
    }

    fn of(messages: &[Message]) -> Self {
        let mut breakdown = Self::default();
        for message in messages {
            for block in &message.content {
                breakdown.add(message.role, block);
            }
        }
        breakdown
    }
}

/// The tokens of a block, at the local estimate of 4 bytes per token.
fn estimate(block: &ContentBlock) -> u64 {
    serde_json::to_vec(block).map_or(0, |json| (json.len() as u64).div_ceil(4))
}

/// The tokens of a measured request in the context: what it read and what it answered.
const fn in_context(usage: &TokenUsage) -> u64 {
    usage.input + usage.cache_read + usage.cache_write + usage.output
}

impl Runtime {
    /// How much of its model's context window the thread uses now (#151).
    pub async fn context_usage(&self, thread: ThreadId) -> Result<ContextUsage, RuntimeError> {
        let (transcript, requests, workspace_root) = self
            .inner
            .db
            .run(move |db| {
                let record = db.thread(thread)?;
                Ok((
                    db.load_transcript(thread)?,
                    db.request_usage(thread)?,
                    db.workspace_root(record.workspace_id)?,
                ))
            })
            .await?;
        let model = transcript
            .turns
            .last()
            .map(|record| record.turn.model.clone());
        let last = requests
            .iter()
            .filter(|request| request.purpose == Purpose::Conversation)
            .max_by_key(|request| request.requested_at);
        let (messages, compactions) = flatten(transcript);
        let now = ContextBreakdown::of(&view::of(messages.clone(), &compactions, None).messages);
        let Some(last) = last else {
            return Ok(ContextUsage {
                model,
                breakdown: now,
                ..ContextUsage::default()
            });
        };
        let then = read_at(messages, &compactions, last.requested_at).messages();
        let system_and_tools = in_context(&last.usage).saturating_sub(then);
        let breakdown = ContextBreakdown {
            system_and_tools,
            ..now
        };
        let window = match &model {
            Some(model) => self.window(model, workspace_root.as_deref()).await,
            None => None,
        };
        Ok(ContextUsage {
            used: Some(system_and_tools + breakdown.messages()),
            window,
            model,
            breakdown,
        })
    }

    /// The context window of the model in its provider's catalog; none for an external agent or
    /// when the catalog does not tell it.
    async fn window(
        &self,
        model: &ModelRef,
        workspace_root: Option<&std::path::Path>,
    ) -> Option<u64> {
        let settings = self.inner.live_settings(workspace_root).ok()?;
        if agents::external(&settings, &model.provider_id).unwrap_or(true) {
            return None;
        }
        let spec = model::ModelSpec::new(&model.provider_id, &model.model_id);
        match model::prepare(&self.inner.providers, &settings, &spec, None).await {
            Ok(Ok(prepared)) => prepared
                .model
                .context_window
                .or_else(|| trigger::usable_window(&prepared.model)),
            _ => None,
        }
    }
}

/// The breakdown of the thread as the request at `at` read it: with the markers recorded by then.
fn read_at(messages: Vec<Message>, compactions: &[Compaction], at: Timestamp) -> ContextBreakdown {
    let before: Vec<Compaction> = compactions
        .iter()
        .filter(|compaction| compaction.created_at <= at)
        .cloned()
        .collect();
    ContextBreakdown::of(&view::of(messages, &before, None).messages)
}
