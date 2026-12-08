//! Soft compaction (#168), as the reference's: it frees context at once, with no model request,
//! by trimming old tool results while every message of the person and of the agent stays.
//!
//! It trims by a budget of bytes (#180), the [`MAX_BYTES_SETTING`]: while what the thread's next
//! request carries passes the budget, the oldest tool result left is replaced by a note of how
//! much was cut, and the results of the newest message, the ones the model is answering, stay
//! whole. A thread within the budget, or with no old result left to trim, has nothing to trim. The
//! marker records each trimmed result, and the requests that follow read the thread with them in
//! place of the originals. The stored transcript stays whole.

use std::collections::HashMap;

use trama_core::{
    CompactionContent, CompactionMethod, ContentBlock, Message, Purpose, TruncatedCall, Turn,
};

use super::{Billed, Compacted, Job, Measured, Method, Pending};
use crate::usage::Attempts;

/// The setting of the budget of soft compaction, in bytes (#180).
pub const MAX_BYTES_SETTING: &str = "compaction.soft_max_bytes";

/// The budget of a thread when the setting has none, and its ceiling: 64 KiB, as the reference's
/// `summary::soft_compaction_maximum_bytes` (`0x10000`).
pub const DEFAULT_MAX_BYTES: usize = 64 * 1024;

/// The setting of the budget of soft compaction in a subagent's thread, in bytes (#181).
pub const SUBAGENT_MAX_BYTES_SETTING: &str = "compaction.subagent_soft_max_bytes";

/// The budget of a subagent's thread when the setting has none, and its ceiling: 128,000 bytes,
/// as the reference gives a child thread (`0x1f400`).
pub const SUBAGENT_DEFAULT_MAX_BYTES: usize = 128_000;

/// Why soft compaction did not compact: the thread fits the budget, or no old result is left.
pub const NOTHING_TO_TRIM: &str = "no old tool result is left to trim within the budget";

/// How a trimmed result starts, so a second soft compaction does not trim it again.
const TRIMMED: &str = "[Trimmed by soft compaction:";

/// Soft compaction as a [`Method`]: the marker comes out of the messages, without a request.
pub struct Soft {
    max_bytes: usize,
}

impl Soft {
    /// Soft compaction to `max_bytes`.
    pub const fn new(max_bytes: usize) -> Self {
        Self { max_bytes }
    }
}

impl Method for Soft {
    fn method(&self) -> CompactionMethod {
        CompactionMethod::Soft
    }

    fn billed(&self, turn: &Turn) -> Billed {
        // No request goes out, so nothing is ever recorded under these names.
        Billed {
            purpose: Purpose::CompactionSummary,
            access_provider: turn.model.provider_id.clone(),
            model_provider: None,
            model: turn.model.model_id.clone(),
            in_turn: false,
        }
    }

    fn compact<'a>(&'a self, job: Job<'a>) -> Pending<'a> {
        let compacted = match trimmed(job.messages, self.max_bytes) {
            Some(content) => Compacted::Done {
                content,
                attempts: Attempts::default(),
                measured: Measured::Yes,
            },
            None => Compacted::Failed {
                message: NOTHING_TO_TRIM.to_owned(),
                attempts: Attempts::default(),
            },
        };
        Box::pin(std::future::ready(compacted))
    }
}

/// The marker of the soft compaction of `messages` to `max_bytes`, as the request reads them, or
/// `None` when they fit the budget or no old result is left to trim.
pub fn trimmed(messages: &[Message], max_bytes: usize) -> Option<CompactionContent> {
    let mut total: usize = messages
        .iter()
        .flat_map(|message| &message.content)
        .map(bytes)
        .sum();
    if total <= max_bytes {
        return None;
    }
    let tools: HashMap<&str, &str> = messages
        .iter()
        .flat_map(|message| &message.content)
        .filter_map(|block| match block {
            ContentBlock::ToolUse { id, name, .. } => Some((id.as_str(), name.as_str())),
            _ => None,
        })
        .collect();
    let old = messages.len().saturating_sub(1);
    let mut truncated = Vec::new();
    for block in messages[..old].iter().flat_map(|message| &message.content) {
        if total <= max_bytes {
            break;
        }
        let ContentBlock::ToolResult {
            tool_use_id,
            content,
            ..
        } = block
        else {
            continue;
        };
        let kept = note(content.len());
        if content.starts_with(TRIMMED) || kept.len() >= content.len() {
            continue;
        }
        total -= content.len() - kept.len();
        truncated.push(TruncatedCall {
            tool_use_id: tool_use_id.clone(),
            tool: tools
                .get(tool_use_id.as_str())
                .map_or_else(String::new, |tool| (*tool).to_owned()),
            content: kept,
        });
    }
    (!truncated.is_empty()).then_some(CompactionContent::Soft { truncated })
}

/// What stays of a trimmed result of `removed` bytes.
fn note(removed: usize) -> String {
    format!("{TRIMMED} {removed} bytes of this tool result were removed.]")
}

/// The bytes the block takes in a request.
fn bytes(block: &ContentBlock) -> usize {
    match block {
        ContentBlock::Text { text } => text.len(),
        ContentBlock::ToolUse { name, input, .. } => name.len() + input.to_string().len(),
        ContentBlock::ToolResult { content, .. } => content.len(),
        _ => 0,
    }
}

#[cfg(test)]
#[path = "soft_tests.rs"]
mod tests;
