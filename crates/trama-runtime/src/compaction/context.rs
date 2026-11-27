//! How much of the model's context window the thread uses (#151), for the composer bar's ring
//! and its "View Context Breakdown".
//!
//! The use comes from the usage the database keeps of each request: the tokens of the thread's
//! last conversation request, with its response. A compaction after that request lowers it: what
//! the request carried besides the messages (the system prompt and the tool definitions) stays,
//! and the messages count as the thread reads now, from the markers. The breakdown splits the use
//! by what the request carries, with the messages at the local estimate of 4 bytes per token.

use trama_core::{
    Compaction, CompactionId, ContentBlock, Message, ModelRef, Role, ThreadId, TokenUsage,
    external::ExternalBlock,
};
use trama_db::{RequestUsage, TurnRecord};

use super::view::{self, SUMMARY_INTRO};
use super::{NativeApi, flatten, trigger};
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

    fn within(mut self, measured: u64) -> Self {
        let estimated = self.messages();
        if estimated > measured {
            for part in [
                &mut self.user_messages,
                &mut self.assistant_prose,
                &mut self.tool_inputs,
                &mut self.tool_outputs,
                &mut self.thinking,
                &mut self.compaction,
            ] {
                let scaled = u128::from(*part) * u128::from(measured) / u128::from(estimated);
                *part = u64::try_from(scaled).unwrap_or(measured);
            }
        }
        self.system_and_tools = measured - self.messages();
        self
    }
}

/// The tokens of a block, at the local estimate of 4 bytes per token.
fn estimate(block: &ContentBlock) -> u64 {
    serde_json::to_vec(block).map_or(0, |json| (json.len() as u64).div_ceil(4))
}

/// The tokens of a measured request in the context: what it read and what it answered.
const fn in_context(usage: &TokenUsage) -> u64 {
    usage
        .input
        .saturating_add(usage.cache_read)
        .saturating_add(usage.cache_write)
        .saturating_add(usage.output)
}

impl Runtime {
    /// How much of its model's context window the thread uses now (#151).
    pub async fn context_usage(&self, thread: ThreadId) -> Result<ContextUsage, RuntimeError> {
        let (transcript, last, manual, workspace_root) = self
            .inner
            .db
            .run(move |db| {
                let (transcript, last, manual) = db.load_context_snapshot(thread)?;
                let workspace = db.workspace_root(transcript.thread.workspace_id)?;
                Ok((transcript, last, manual, workspace))
            })
            .await?;
        let model = transcript
            .turns
            .last()
            .map(|record| record.turn.model.clone());
        if let Some(context) = agent_context(&transcript.turns) {
            return Ok(ContextUsage {
                used: Some(context.used),
                window: Some(context.size),
                model,
                breakdown: ContextBreakdown::of(&flatten(transcript).0).within(context.used),
            });
        }
        let last = last.filter(|request| {
            model.as_ref().is_none_or(|model| {
                model.provider_id == request.access_provider
                    || self
                        .inner
                        .live_settings(workspace_root.as_deref())
                        .is_ok_and(|settings| {
                            matches!(agents::external(&settings, &model.provider_id), Ok(false))
                        })
            })
        });
        let request_turn = last
            .as_ref()
            .and_then(|request| request.round)
            .and_then(|round| {
                transcript
                    .turns
                    .iter()
                    .find(|turn| turn.turn.id == round.turn)
                    .map(|turn| turn.turn.model.clone())
            });
        let (messages, compactions) = flatten(transcript);
        let Some(last) = last else {
            return Ok(ContextUsage {
                model,
                breakdown: ContextBreakdown::of(&view::of(messages, &compactions, None).messages),
                ..ContextUsage::default()
            });
        };
        let breakdown = measured_breakdown(messages, &compactions, &last, manual);
        let window = self
            .window(&last, request_turn.as_ref(), workspace_root.as_deref())
            .await;
        Ok(ContextUsage {
            used: Some(
                breakdown
                    .system_and_tools
                    .saturating_add(breakdown.messages()),
            ),
            window,
            model,
            breakdown,
        })
    }

    /// The context window of the model in its provider's catalog; none for an external agent or
    /// when the catalog does not tell it.
    async fn window(
        &self,
        request: &RequestUsage,
        turn_model: Option<&ModelRef>,
        workspace_root: Option<&std::path::Path>,
    ) -> Option<u64> {
        let settings = self.inner.live_settings(workspace_root).ok()?;
        if agents::external(&settings, &request.access_provider).unwrap_or(true) {
            return None;
        }
        let model = turn_model
            .filter(|turn| turn.provider_id == request.access_provider)
            .map_or(request.model.as_str(), |turn| turn.model_id.as_str());
        let spec = model::ModelSpec::new(&request.access_provider, model);
        match model::prepare(&self.inner.providers, &settings, &spec, None).await {
            Ok(Ok(prepared)) => prepared
                .model
                .context_window
                .or_else(|| trigger::usable_window(&prepared.model)),
            _ => None,
        }
    }
}

fn agent_context(turns: &[TurnRecord]) -> Option<trama_core::external::ContextUsage> {
    let provider = &turns.last()?.turn.model.provider_id;
    turns
        .iter()
        .rev()
        .take_while(|record| &record.turn.model.provider_id == provider)
        .flat_map(|record| record.messages.iter().rev())
        .flat_map(|message| message.content.iter().rev())
        .find_map(|block| match block {
            ContentBlock::External(ExternalBlock::Session(session)) => session.usage.clone(),
            _ => None,
        })
}

fn measured_breakdown(
    messages: Vec<Message>,
    compactions: &[Compaction],
    last: &RequestUsage,
    manual: Option<CompactionId>,
) -> ContextBreakdown {
    let api = match last.access_provider.as_str() {
        "openai" | "chatgpt" => Some(NativeApi::Responses),
        _ => None,
    };
    let total = in_context(&last.usage);
    let later = compactions.iter().position(|marker| {
        marker.created_at > last.requested_at
            || (Some(marker.id) == manual
                && last.round.is_some_and(|round| marker.turn_id == round.turn))
    });
    let Some(later) = later else {
        return ContextBreakdown::of(&view::of(messages, compactions, api).messages).within(total);
    };
    let before = view::of(messages.clone(), &compactions[..later], api);
    let before = ContextBreakdown::of(&before.messages);
    let now = ContextBreakdown::of(&view::of(messages, compactions, api).messages);
    let removed = before.messages().saturating_sub(now.messages());
    now.within(total.saturating_sub(removed))
}
